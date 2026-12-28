# Environment variables

Every environment variable Hangar and its installer read, and the ones Hangar sets for the programs it starts. Use this page when you script Hangar, install it somewhere unusual, or write a command that runs inside an automation.

## Variables Hangar reads

| Variable | What it does | Default |
|---|---|---|
| `HANGAR_HOME` | The [home folder](../operate/home-folder.md) every command works on. The `--home` flag overrides it. | `~/Hangar` |
| `HANGAR_LOG` | How much `hangar serve` and the other commands log to stderr. It takes the usual `tracing` filter syntax, for example `debug` or `warn`. | `info` (also used when the value is not a valid filter) |
| `HOME` | Where `~` points in paths in your definitions, where Hangar looks for the AI tools' skill folders (`hangar skills install`) and, on macOS, where it looks for `~/Applications` and your default browser. | set by your system |
| `PATH` | Where Hangar finds the AI tools (`claude`, `codex`, `agy`), `gh`, and the programs your automations name. Runs get it too. | set by your system |
| `DBUS_SESSION_BUS_ADDRESS` | Linux: the desktop session bus Hangar sends desktop notifications through. | none |
| `XDG_RUNTIME_DIR` | Linux: when the variable above is empty, Hangar looks for `$XDG_RUNTIME_DIR/bus`. With neither, there are no desktop notifications and alerts go to your chats only. | none |
| `WSL_DISTRO_NAME` | Linux: one of the signals Hangar uses to tell it runs inside WSL2. | set by WSL |

```sh
HANGAR_HOME=~/work-hangar hangar check     # a second, separate home
HANGAR_LOG=debug hangar serve              # more detail in the log
```

### Variables that point at secrets

Hangar also reads a list of variables that name where a tool keeps its credentials (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GH_CONFIG_DIR`, `KUBECONFIG`, `AWS_SHARED_CREDENTIALS_FILE` and others). It does not use them: it adds the place each one names to the paths no run may read. The full list is in [Writing definitions](../definitions.md#automationyaml), under "What runs never read or inherit".

## What AI tools get

A run's AI tool starts from a cleared environment and gets back only:

- **Every tool:** `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `TERM`, `TZ`, `TMPDIR`, `XDG_CACHE_HOME`, `__CF_USER_TEXT_ENCODING` (macOS), the proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, in both cases) and the CA settings (`SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`, `REQUESTS_CA_BUNDLE`), plus variables starting `LC_`. A proxy address loses its user name and password, and so does any `*_BASE_URL` variable (such as `ANTHROPIC_BASE_URL`) unless `pass_env` names it.
- **Claude Code:** variables starting `ANTHROPIC_`, and `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_MAX_OUTPUT_TOKENS`.
- **Codex:** variables starting `OPENAI_`, and `CODEX_HOME`.
- **Antigravity:** variables starting `GEMINI_`, and `GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_LOCATION`.

To hand a tool more, name the variable in `pass_env` in `hangar.yaml` (Hangar warns when the name looks like a secret). See [hangar.yaml](../definitions.md#hangaryaml) and the [security model](../operate/security-model.md).

## Variables Hangar sets

Hangar sets these on the programs it starts for you, so a script can find its way around. The "Set for" column says which. A run's inputs are never put in the environment; a command executor reads them from a file.

| Variable | Set for | Holds |
|---|---|---|
| `HANGAR_AUTOMATION` | every run and event sources | The automation's id. |
| `HANGAR_AUTOMATION_DIR` | every run | The absolute path of the automation's folder. |
| `HANGAR_WORKSPACE` | command executors | The run's workspace, an absolute path. |
| `HANGAR_RUN_ID` | every run | The run's id. |
| `HANGAR_RUN_DIR` | command executors | The run's records folder, an absolute path. A command writes `result.json` there. |
| `HANGAR_INPUTS_FILE` | command executors | A file holding the run's inputs as JSON. Inputs are never put in the environment itself. |
| `HANGAR_EVENT_FILE` | every run started by an event | A file holding the event as JSON. |
| `HANGAR_LAST_POLLED_AT` | event sources | When Hangar last polled the source (RFC 3339). Missing on the first poll. |
| `TMPDIR`, `TMP`, `TEMP` | every run | A `.tmp` folder inside the run's workspace, the one place every AI tool may write. |
| `PYTHONDONTWRITEBYTECODE` | every run | `1`, so Python does not write bytecode beside files a run reads. |

## Variables the installer reads

`install.sh` is the script behind the one-line install. It reads these, all optional:

| Variable | What it does | Default |
|---|---|---|
| `HANGAR_VERSION` | The release to install, for example `v0.2.0`. | `latest` |
| `HANGAR_INSTALL_DIR` | The folder to put `hangar` in. A relative path counts from where you run the script. | `~/.local/bin` |
| `HANGAR_ALLOW_UNVERIFIED` | `1` installs without the GitHub CLI, checking only the SHA-256, not where the build came from. The script warns. Any other value changes nothing. | unset: `gh` is required |
| `HANGAR_REPO` | Another `owner/name` repository to install from. The script says it is not the official one. | `hangar-ops/hangar` |

```sh
HANGAR_VERSION=v0.2.0 HANGAR_INSTALL_DIR=/usr/local/bin sh install.sh
```

## Next steps

- [Command line reference](cli.md): the `--home` flag and every command.
- [Security model](../operate/security-model.md): what runs may read and inherit.
- [Troubleshooting](../operate/troubleshooting.md): when the install or a start fails.
