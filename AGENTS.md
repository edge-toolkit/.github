# Agent instructions for edge-toolkit/.github

## What "github-metrics" and "plugin" mean here

- "github-metrics" is the mjun0812/github-metrics tool (`metrics-cli`), pinned
  in `mise.toml` and run by `mise run render`: it fills the markers in
  `profile/TEMPLATE.md` to generate `profile/README.md` and the SVGs in
  `profile/`, from the configs in `config/metrics/`.
- A "plugin" for it is a **metrics-cli WASM plugin** (see the tool's
  `docs/wasm-plugins.md` and `--wasm-info`), never a Claude Code plugin, IDE
  extension, or any other host's plugin. Before building anything called a
  plugin, read `mise.toml` and `config/metrics/` to see what the repo already
  uses — the surrounding tooling defines the words, not the agent's own
  ecosystem.
- Plugin output goes through the template: a marker in `profile/TEMPLATE.md`
  places its markdown section; do not write into `profile/README.md`, which is
  generated.

## Secrets

- Zero keys. Never store private keys, API keys, tokens or other credentials
  anywhere in this org's repos or tooling: not in repo files, not in committed
  or synced settings (`settings.json` including its `env` block, plugin
  `userConfig`/`pluginConfigs`, `.claude/settings*.json`, `.mcp.json`), and not
  in GitHub Actions secrets or workflow env.
- When a service offers both an authenticated API and keyless public endpoints,
  use the keyless endpoints. For Open Hub (openhub.net) metrics, that is the
  public widget endpoints (`/p/<project>/widgets/…`), which need no API key —
  never the XML API, which does.
- Tooling must work identically on a developer machine and in CI without any
  secret being provisioned in either. The one exception is GitHub itself:
  `metrics-cli` reads the GitHub API with the token GitHub provides on its own
  (the workflow's automatic `GITHUB_TOKEN` in CI, `gh auth token` locally) —
  that token is ephemeral and never stored, and the rule above is about
  third-party credentials.
