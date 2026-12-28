# Desktop and mobile UI tests

With Bun, Node.js and Google Chrome installed, run from the repository root:

```sh
bun install --cwd apps/desktop --frozen-lockfile
bun install --cwd apps/mobile --frozen-lockfile
bun run --cwd apps/desktop test
```

This runs the Node tests and both apps’ browser scenarios without updating images. The browser checks assert behavior and layout, not pixel comparisons.

To regenerate the tracked documentation images explicitly, run `bun run --cwd apps/desktop screenshots`.

The screenshots capture the Desktop frontend and Bob Remote’s chat screen in headless Chrome. [hero.html](hero.html) frames the mobile capture over True Black Desktop for `bob.png`. The light and dark captures are combined diagonally in `conversation.png`. Both composites are 4800 × 2700 (16:9) in `docs/screenshots/`.

Edit [fixture.js](fixture.js) for the conversation and Git diff or [mobile.jsx](mobile.jsx) for the mobile approval. Both use fictional data and mocked Tauri commands. No provider account, phone pairing or saved sessions are needed.
