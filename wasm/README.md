# WASM plugins for github-metrics

A Cargo workspace of WASM plugins for
[mjun0812/github-metrics](https://github.com/mjun0812/github-metrics) (see its
`docs/wasm-plugins.md` for the interface), rendered into the org profile via
the markers in `profile/TEMPLATE.md`.

**Zero keys** (per `AGENTS.md`): every plugin reads only keyless public
endpoints; the host sends no token or cookie, modules reach only the hosts
their manifests declare, and only while the run passes
`plugins_wasm_network=yes` (see `[tasks.render]` in the root `mise.toml`).

## Crates

| Crate       | What it is                                                                            |
| ----------- | ------------------------------------------------------------------------------------- |
| `abi`       | Shared plumbing: the plugin ABI, host-gated HTTP, text escaping and number formatting |
| `openhub`   | Open Hub (openhub.net) project metrics from its public widgets                        |
| `codecov`   | Per-repository coverage and a coverage-over-time chart from Codecov's public v2 API   |
| `flakiness` | Per-project test health and a tests-per-day chart from flakiness.io's public API      |
| `sloc`      | Lines of code per repository, and the org total, from sloc.xyz's public badges        |

### openhub inputs

| Input                     | Default        | Meaning                                       |
| ------------------------- | -------------- | --------------------------------------------- |
| `plugin_openhub`          | —              | `yes` enables the plugin                      |
| `plugin_openhub_projects` | `edge-toolkit` | Comma-separated Open Hub url_names, at most 8 |

A project not registered on Open Hub renders as a note, not a failure.

### codecov inputs

| Input                | Default             | Meaning                   |
| -------------------- | ------------------- | ------------------------- |
| `plugin_codecov`     | —                   | `yes` enables the plugin  |
| `plugin_codecov_org` | the envelope's user | The Codecov owner to list |

Repositories without coverage are left out; the coverage-over-time chart is
drawn into the plugin's SVG, which the markdown section embeds as
`codecov.svg`.

### flakiness inputs

| Input                  | Default             | Meaning                       |
| ---------------------- | ------------------- | ----------------------------- |
| `plugin_flakiness`     | —                   | `yes` enables the plugin      |
| `plugin_flakiness_org` | the envelope's user | The flakiness.io organization |

One anonymous GET lists the organization's public projects with their latest
test outcomes and a per-day sparkline, which the markdown section embeds as
`flakiness.svg`.

### sloc inputs

| Input               | Default             | Meaning                               |
| ------------------- | ------------------- | ------------------------------------- |
| `plugin_sloc`       | —                   | `yes` enables the plugin              |
| `plugin_sloc_org`   | the envelope's user | The GitHub owner                      |
| `plugin_sloc_repos` | —                   | Comma-separated repositories to count |

sloc.xyz rounds its badge values, so every count (and the org total) is
approximate; the section says so.

## Building and testing

`mise run wasm` (from the repo root) builds every plugin (wasm32-wasip1) into
the git-ignored `bin/wasm/`; `mise run render` depends on it and passes
`plugins_wasm` / `plugins_wasm_network`, which a config file cannot set.

```sh
mise run wasm-test      # host-side unit tests for the whole workspace
mise run wasm           # build bin/wasm/*.wasm
mise x -- metrics-cli --wasm-info bin/wasm/openhub.wasm   # or any other module
```

The openhub fixture test also runs against really fetched widget HTML when
`OPENHUB_FIXTURE_DIR` names a folder of saved `project_*.html` files.
