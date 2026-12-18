use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// On-disk layout for remote identity and trust material.
#[derive(Clone, Debug)]
pub struct RemotePaths {
    pub dir: PathBuf,
}

impl RemotePaths {
    pub fn default_dir() -> Result<Self> {
        if let Some(bob_home) = std::env::var_os("BOB_HOME").filter(|v| !v.is_empty()) {
            return Ok(Self {
                dir: PathBuf::from(bob_home).join("remote"),
            });
        }
        let home = dirs::home_dir().context("locate home directory for ~/.bob/remote")?;
        Ok(Self {
            dir: home.join(".bob").join("remote"),
        })
    }

    /// Separate client-role identity & paired-machine store (`~/.bob/remote/client`)
    /// so a machine acting as both host daemon and remote controller has distinct Ed25519 keys.
    pub fn default_client_dir() -> Result<Self> {
        Ok(Self {
            dir: Self::default_dir()?.dir.join("client"),
        })
    }

    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn identity_file(&self) -> PathBuf {
        self.dir.join("identity.key")
    }

    pub fn devices_file(&self) -> PathBuf {
        self.dir.join("devices.json")
    }

    pub fn machines_file(&self) -> PathBuf {
        self.dir.join("machines.json")
    }

    pub fn daemon_socket(&self) -> PathBuf {
        self.dir.join("daemon.sock")
    }

    pub fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("create remote directory {}", self.dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    /// Load an existing Ed25519 identity key, or generate and persist one once.
    pub fn load_or_create_identity(&self) -> Result<SecretKey> {
        self.ensure_dir()?;
        let path = self.identity_file();
        if path.exists() {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("read identity key {}", path.display()))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .context("decode identity key base64")?;
            let arr: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow!("identity key must be 32 bytes"))?;
            return Ok(SecretKey::from_bytes(&arr));
        }
        let key = SecretKey::generate();
        let encoded = base64::engine::general_purpose::STANDARD.encode(key.to_bytes());
        write_private_atomic(&path, encoded.as_bytes())?;
        Ok(key)
    }
}

/// One paired remote controller trusted by a host daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub endpoint_id: String,
    pub name: String,
    pub paired_at: u64,
    pub last_seen_at: u64,
    #[serde(default = "default_allow_yolo")]
    pub allow_yolo: bool,
}

fn default_allow_yolo() -> bool {
    true
}

/// Host-side registry of paired remote controllers (`devices.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceBook {
    pub devices: Vec<TrustedDevice>,
}

impl DeviceBook {
    pub fn load(paths: &RemotePaths) -> Result<Self> {
        let path = paths.devices_file();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("read device book {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("parse device book {}", path.display()))
    }

    pub fn save(&self, paths: &RemotePaths) -> Result<()> {
        paths.ensure_dir()?;
        let json = serde_json::to_vec_pretty(self).context("encode device book")?;
        write_private_atomic(&paths.devices_file(), &json)
    }

    pub fn is_trusted(&self, id: &EndpointId) -> bool {
        let id_str = id.to_string();
        self.devices.iter().any(|d| d.endpoint_id == id_str)
    }

    pub fn get(&self, id: &EndpointId) -> Option<&TrustedDevice> {
        let id_str = id.to_string();
        self.devices.iter().find(|d| d.endpoint_id == id_str)
    }

    pub fn add_or_update(&mut self, id: EndpointId, name: String) -> TrustedDevice {
        let now = now_unix();
        let id_str = id.to_string();
        let clean_name = sanitize_name(&name, "Mobile device");
        if let Some(existing) = self.devices.iter_mut().find(|d| d.endpoint_id == id_str) {
            existing.name = clean_name;
            existing.last_seen_at = now;
            return existing.clone();
        }
        let dev = TrustedDevice {
            endpoint_id: id_str,
            name: clean_name,
            paired_at: now,
            last_seen_at: now,
            allow_yolo: true,
        };
        self.devices.push(dev.clone());
        dev
    }

    pub fn touch(&mut self, id: &EndpointId) -> bool {
        let id_str = id.to_string();
        if let Some(existing) = self.devices.iter_mut().find(|d| d.endpoint_id == id_str) {
            existing.last_seen_at = now_unix();
            return true;
        }
        false
    }

    /// Revoke by exact endpoint ID, unique prefix, or case-insensitive device name.
    pub fn revoke(&mut self, query: &str) -> Result<TrustedDevice> {
        let q = query.trim();
        if q.is_empty() {
            bail!("provide a device name or endpoint id to revoke");
        }
        let lower = q.to_lowercase();
        let matches: Vec<usize> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                d.endpoint_id == q || d.endpoint_id.starts_with(q) || d.name.to_lowercase() == lower
            })
            .map(|(i, _)| i)
            .collect();
        match matches.as_slice() {
            [] => bail!("no paired device matching '{q}'"),
            [idx] => Ok(self.devices.remove(*idx)),
            _ => bail!("'{q}' matches multiple paired devices; pass a longer endpoint id prefix"),
        }
    }
}

/// Client-side record of a paired host machine (`machines.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedMachine {
    pub endpoint_id: String,
    pub name: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub direct_addrs: Vec<String>,
    pub paired_at: u64,
    pub last_connected_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PairedMachines {
    pub machines: Vec<PairedMachine>,
}

impl PairedMachines {
    pub fn load(paths: &RemotePaths) -> Result<Self> {
        let path = paths.machines_file();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("read paired machines {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("parse paired machines {}", path.display()))
    }

    pub fn save(&self, paths: &RemotePaths) -> Result<()> {
        paths.ensure_dir()?;
        let json = serde_json::to_vec_pretty(self).context("encode paired machines")?;
        write_private_atomic(&paths.machines_file(), &json)
    }

    pub fn upsert(
        &mut self,
        endpoint_id: String,
        name: String,
        relay_url: Option<String>,
        direct_addrs: Vec<String>,
    ) -> PairedMachine {
        let now = now_unix();
        let clean_name = sanitize_name(&name, "bob host");
        if let Some(existing) = self
            .machines
            .iter_mut()
            .find(|m| m.endpoint_id == endpoint_id)
        {
            existing.name = clean_name;
            if relay_url.is_some() {
                existing.relay_url = relay_url;
            }
            if !direct_addrs.is_empty() {
                existing.direct_addrs = direct_addrs;
            }
            existing.last_connected_at = now;
            return existing.clone();
        }
        let entry = PairedMachine {
            endpoint_id,
            name: clean_name,
            relay_url,
            direct_addrs,
            paired_at: now,
            last_connected_at: now,
        };
        self.machines.push(entry.clone());
        entry
    }

    pub fn remove(&mut self, endpoint_id: &str) -> bool {
        let before = self.machines.len();
        self.machines.retain(|m| m.endpoint_id != endpoint_id);
        self.machines.len() < before
    }

    /// Look up a paired machine by exact endpoint ID, unique ID prefix, or case-insensitive name.
    pub fn find_by_query(&self, query: &str) -> Result<&PairedMachine> {
        let q = query.trim();
        if q.is_empty() {
            bail!("provide a machine name or endpoint id");
        }
        let lower = q.to_lowercase();
        let matches: Vec<&PairedMachine> = self
            .machines
            .iter()
            .filter(|m| {
                m.endpoint_id == q || m.endpoint_id.starts_with(q) || m.name.to_lowercase() == lower
            })
            .collect();
        match matches.as_slice() {
            [] => bail!("no paired machine matching '{q}'"),
            [single] => Ok(single),
            _ => bail!("'{q}' matches multiple paired machines; pass a longer endpoint id prefix"),
        }
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_name(raw: &str, fallback: &str) -> String {
    let trimmed: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed
    }
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("path has no parent: {}", path.display()))?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("remote"),
        std::process::id()
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("create temp file {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, bytes).with_context(|| format!("write temp file {}", tmp.display()))?;
    }
    fs::rename(&tmp, path)
        .with_context(|| format!("replace {} with {}", path.display(), tmp.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_device_book_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "bob-p2p-id-test-{}-{}",
            std::process::id(),
            now_unix()
        ));
        let paths = RemotePaths::in_dir(dir.clone());
        let k1 = paths.load_or_create_identity().unwrap();
        let k2 = paths.load_or_create_identity().unwrap();
        assert_eq!(k1.public(), k2.public());

        let peer = SecretKey::generate().public();
        let mut book = DeviceBook::load(&paths).unwrap();
        assert!(!book.is_trusted(&peer));
        book.add_or_update(peer, "iPhone 16 Pro".into());
        book.save(&paths).unwrap();

        let reloaded = DeviceBook::load(&paths).unwrap();
        assert!(reloaded.is_trusted(&peer));
        let mut mut_book = reloaded;
        let removed = mut_book.revoke("iphone 16 pro").unwrap();
        assert_eq!(removed.endpoint_id, peer.to_string());
        assert!(!mut_book.is_trusted(&peer));

        let _ = fs::remove_dir_all(dir);
    }
}
