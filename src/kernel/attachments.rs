use crate::kernel::model::{
    ArtifactId, AttachmentData, AttachmentSummary, CommandId, ImageAttachment, RequestSpec,
};
use crate::kernel::store::{artifact_bytes, full_artifact_bytes};
use crate::types::ContentBlock;
use anyhow::{bail, ensure};
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
pub(crate) const MAX_ATTACHMENTS_PER_SUBMISSION: usize = 8;
pub(crate) const IMAGE_TOKEN_ESTIMATE: usize = 1_600;

pub(crate) const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS submission_attachments(
    submission TEXT NOT NULL REFERENCES submissions(id),
    ordinal INTEGER NOT NULL,
    artifact TEXT NOT NULL REFERENCES artifacts(id),
    media_type TEXT NOT NULL,
    filename TEXT,
    byte_length INTEGER NOT NULL,
    PRIMARY KEY(submission, ordinal)
);
CREATE INDEX IF NOT EXISTS submission_attachments_artifact ON submission_attachments(artifact);
";

pub(crate) fn validate_media_type(media_type: &str) -> anyhow::Result<&'static str> {
    match media_type.trim().to_ascii_lowercase().as_str() {
        "image/png" => Ok("image/png"),
        "image/jpeg" | "image/jpg" => Ok("image/jpeg"),
        "image/webp" => Ok("image/webp"),
        "image/gif" => Ok("image/gif"),
        other => bail!("unsupported image media type: {other}"),
    }
}

pub(crate) fn store_for_submission(
    db: &Connection,
    submission: &CommandId,
    attachments: &[ImageAttachment],
) -> anyhow::Result<()> {
    ensure!(
        attachments.len() <= MAX_ATTACHMENTS_PER_SUBMISSION,
        "at most {MAX_ATTACHMENTS_PER_SUBMISSION} image attachments are allowed per message"
    );
    for (ordinal, attachment) in attachments.iter().enumerate() {
        let media_type = validate_media_type(&attachment.media_type)?;
        let raw = base64_decode(&attachment.data_base64)?;
        ensure!(
            !raw.is_empty() && raw.len() <= MAX_ATTACHMENT_BYTES,
            "image attachment must be 1..={MAX_ATTACHMENT_BYTES} bytes"
        );
        let filename = attachment
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(255).collect::<String>());
        let artifact = artifact_bytes(db, &raw)?;
        db.execute(
            "INSERT INTO submission_attachments(submission,ordinal,artifact,media_type,filename,byte_length) VALUES(?1,?2,?3,?4,?5,?6)",
            params![submission, ordinal as i64, artifact, media_type, filename, raw.len() as i64],
        )?;
    }
    Ok(())
}

pub(crate) fn has_table(db: &Connection) -> anyhow::Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='submission_attachments')",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn list_for_submission(
    db: &Connection,
    submission: &CommandId,
) -> anyhow::Result<Vec<AttachmentSummary>> {
    if !has_table(db)? {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare(
        "SELECT artifact,media_type,filename,byte_length FROM submission_attachments WHERE submission=?1 ORDER BY ordinal",
    )?;
    let rows = stmt.query_map([submission], |r| {
        Ok(AttachmentSummary {
            artifact: ArtifactId(r.get(0)?),
            media_type: r.get(1)?,
            filename: r.get(2)?,
            bytes: r.get::<_, i64>(3)?.max(0) as usize,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn load_attachment(db: &Connection, id: &ArtifactId) -> anyhow::Result<AttachmentData> {
    ensure!(has_table(db)?, "attachment not found");
    let row: Option<(String, Option<String>, i64)> = db
        .query_row(
            "SELECT media_type,filename,byte_length FROM submission_attachments WHERE artifact=?1 LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((media_type, filename, byte_length)) = row else {
        bail!("attachment {} not found", id.0);
    };
    let raw = full_artifact_bytes(db, id)?;
    Ok(AttachmentData {
        artifact: id.clone(),
        media_type,
        filename,
        bytes: byte_length.max(0) as usize,
        data_base64: base64_encode(&raw),
    })
}

pub(crate) fn hydrate_request(db: &Connection, spec: &mut RequestSpec) -> anyhow::Result<()> {
    for message in &mut spec.messages {
        for block in &mut message.content {
            if let ContentBlock::Image {
                data,
                artifact: Some(id),
                ..
            } = block
            {
                if data.is_empty() {
                    let raw = full_artifact_bytes(db, &ArtifactId(id.clone()))?;
                    *data = base64_encode(&raw);
                }
            }
        }
    }
    Ok(())
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> anyhow::Result<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    ensure!(cleaned.len().is_multiple_of(4), "invalid base64 length");
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for (idx, chunk) in cleaned.as_chunks::<4>().0.iter().enumerate() {
        let last = idx + 1 == cleaned.len() / 4;
        let a = val(chunk[0]).ok_or_else(|| anyhow::anyhow!("invalid base64 character"))?;
        let b = val(chunk[1]).ok_or_else(|| anyhow::anyhow!("invalid base64 character"))?;
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        ensure!(
            (!c_pad && !d_pad) || last,
            "unexpected base64 padding before end"
        );
        if c_pad {
            ensure!(d_pad, "invalid base64 padding");
            out.push((a << 2) | (b >> 4));
        } else {
            let c = val(chunk[2]).ok_or_else(|| anyhow::anyhow!("invalid base64 character"))?;
            out.push((a << 2) | (b >> 4));
            if d_pad {
                out.push(((b & 0x0f) << 4) | (c >> 2));
            } else {
                let d = val(chunk[3]).ok_or_else(|| anyhow::anyhow!("invalid base64 character"))?;
                out.push(((b & 0x0f) << 4) | (c >> 2));
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_all_padding_cases() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"hello world!",
            &[0u8, 1, 2, 253, 254, 255],
        ] {
            let encoded = base64_encode(sample);
            let decoded = base64_decode(&encoded).unwrap();
            assert_eq!(decoded, sample);
        }
    }

    #[test]
    fn submission_attachments_persist_by_reference_and_hydrate_for_requests() {
        let dir = std::env::temp_dir().join(format!("bob-att-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("sessions.sqlite");
        let mut store = crate::kernel::store::Store::open(&db_path).unwrap();
        let models = vec![crate::kernel::ModelInfo {
            id: "test/model".into(),
            context_window: 200_000,
        }];
        let created = store
            .command(
                &crate::kernel::Command::CreateSession {
                    id: CommandId::new(),
                    workspace: dir.to_string_lossy().into_owned(),
                    profile: crate::kernel::Profile {
                        model: "test/model".into(),
                        instructions: String::new(),
                        read_only: false,
                        max_requests: 10,
                        reasoning: crate::types::ReasoningEffort::Off,
                    },
                    policy: crate::kernel::Policy::default(),
                },
                &models,
            )
            .unwrap();
        let fake_png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
        let encoded = base64_encode(&fake_png);
        let sub_id = CommandId::new();
        store
            .command(
                &crate::kernel::Command::SubmitWithAttachments {
                    id: sub_id.clone(),
                    thread: created.thread.clone(),
                    text: "What is in this screenshot?".into(),
                    attachments: vec![ImageAttachment {
                        media_type: "image/png".into(),
                        filename: Some("ui.png".into()),
                        data_base64: encoded.clone(),
                    }],
                },
                &models,
            )
            .unwrap();

        let view = store
            .view(Some(created.thread.clone()), None, 20, None)
            .unwrap();
        let entry = view
            .entries
            .iter()
            .find(|e| e.kind == crate::kernel::EntryKind::Submission)
            .unwrap();
        assert_eq!(entry.attachments.len(), 1);
        assert_eq!(entry.attachments[0].filename.as_deref(), Some("ui.png"));
        assert_eq!(entry.attachments[0].bytes, fake_png.len());

        let loaded = load_attachment(&store.db, &entry.attachments[0].artifact).unwrap();
        assert_eq!(loaded.data_base64, encoded);
        assert_eq!(loaded.media_type, "image/png");

        let run_id = crate::kernel::RunId::new();
        store
            .db
            .execute(
                "INSERT INTO runs(id,thread,state,epoch) VALUES(?1,?2,'active',0)",
                params![run_id, created.thread],
            )
            .unwrap();
        crate::kernel::store::consume(&store.db, &sub_id, &run_id).unwrap();

        let (model_art, tokens): (String, i64) = store
            .db
            .query_row(
                "SELECT model,tokens FROM working WHERE thread=?1 ORDER BY ordinal DESC LIMIT 1",
                [&created.thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(tokens >= IMAGE_TOKEN_ESTIMATE as i64);
        let stored_msg =
            crate::kernel::store::load_message(&store.db, &ArtifactId(model_art)).unwrap();
        assert!(matches!(
            &stored_msg.content[1],
            ContentBlock::Image { data, artifact: Some(_), .. } if data.is_empty()
        ));

        let mut spec = RequestSpec {
            model: models[0].clone(),
            workspace: dir.to_string_lossy().into_owned(),
            system: String::new(),
            messages: vec![stored_msg],
            tools: Vec::new(),
            max_tokens: 1024,
            reasoning: crate::types::ReasoningEffort::Off,
        };
        hydrate_request(&store.db, &mut spec).unwrap();
        assert!(matches!(
            &spec.messages[0].content[1],
            ContentBlock::Image { data, media_type, .. } if data == &encoded && media_type == "image/png"
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
