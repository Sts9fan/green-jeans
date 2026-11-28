# Green Jeans

Tools in Rust for working with Method Manager 4 (MM4) methods and workspaces:
read and write `.met` methods, check whether a method fits a workspace's
instrument configuration and fix it, simulate methods, and let AI agents build
methods through MCP.

The formats and rules come from our own workspaces, methods and MM4 run logs,
checked against MM4 itself with small test methods.

## Crates

| Crate | What it does |
|---|---|
| `mm4-format` | Read and write `.met` methods and workspace configuration; command catalog and templates learned from real methods; `compat`, which checks a method against a workspace the way MM4 does |
| `mm4-runner` | Runs methods: flow control, variables, lists, waits, sub-methods, with devices behind a trait and a simulation |
| `theta-odm` | theta ODM modules (thetaTemp, thetaShake, thetaFlex) as a simulated device |
| `gj-mcp` | The MCP server for agents |
| `mm4-remote` | Client for MM4's remote API: start methods, follow them, variables |
| `gj` | The command line |
| `gj-app` | The desktop app, `green-jeans` |

## The app

```bash
cargo run --release -p gj-app -- [WORKSPACE] [--program-data DIR] [--method PATH] [--step N]
```

**Open workspace…** takes a workspace folder, or a folder of them (pick one
from the list); **Recent** reopens one. MM4's ProgramData lists (tip boxes, tip
types) are found from the workspace: an installed MM4's ProgramData, or a
folder nearby named for the instrument (`LO491` for "LO491 gj 96SV") holding
`*.TipboxType.config` and the like. `⋯` picks one by hand. `gj` and the MCP
server find it the same way when `--program-data` isn't given. Every method
is marked ✓ or ✗ for whether MM4 will open it here. Pick a method to see its
steps, indented by block, with problems marked in red; pick a step to see what's
wrong with it and edit its parameters. Problems gj knows how to fix have a
button or a list right beside them: use the workspace's device of the same
kind, relink labware by name, swap in another labware type, replace a missing
location or profile name everywhere, or enable a disabled End If.
A missing or disabled head (96SV, VVP96, …) opens **Missing heads**: pick
where to bring each head from (other workspaces' configs and their `.bak`s are
offered, or browse for one; a head can come in under the name the method uses), and Green Jeans makes a
copy of the workspace with them and reopens the method there. **Deploy to
MM4…** copies a workspace Green Jeans made into MM4's Workspaces folder
(close MM4 first; a copy already there is moved to `gj-replaced`). **Add step**
inserts any command the workspace's devices use, shaped from real methods.
Steps can be moved (⌥↑/⌥↓), duplicated (⌘D), copied, cut and pasted (⌘C/⌘X/⌘V),
enabled or disabled and deleted (⌫), with Undo/Redo (⌘Z/⇧⌘Z); ↑/↓ move the
selection. In the step editor, true/false parameters are checkboxes and
parameters naming a motion profile, VVP pressure, gripper speed, tip type,
location or layout plate have a ▾ list of what this workspace has (the text
stays editable, for variables).
Check, Simulate and Save as… (saving
keeps a `.met.bak` of anything it replaces). `--screenshot OUT.bmp` saves an
image of the window and closes.

### Views and the Lynx builder

- **Steps / Text / Worktable** tabs: the step list; the method as a recipe
  you can edit and apply (**+ New method** starts one); and the worktable
  drawn to scale with the method's labware (tips, plates, waste; labware the
  workspace doesn't define is outlined in red). Click a plate to mark every
  step that uses it.
- **Lynx builder** (top bar): every component of each device config
  (Lynx.config, …) with its settings; change them, enable/disable, remove,
  or add a head/tool from another configuration. Changes go to a workspace
  copy gj made (a new one if needed), never your own workspace.
- **Missing heads** can also move a method to a head the workspace has
  (**Use 96SV instead**): its steps become real steps of that head, values
  kept; anything that doesn't carry over is listed.

### Agent panel

Click **Agent**, pick an agent (Claude Code via `claude-agent-acp`, Codex via
`codex-acp`, Gemini CLI, OpenCode, or any ACP command) and Start. The app talks
to it over ACP and gives it the green-jeans MCP server with the open workspace
already loaded. Ask for a method in plain words; tool calls and permission
requests show in the panel, and the agent's drafts appear under "Agent drafts"
and update live as it edits them. Open one to check, simulate, adjust and save it.

`green-jeans WORKSPACE --agent-run "PROMPT"` runs one request through Claude Code
without the window (green-jeans tools allowed, anything else refused) and
prints what happened.

## The `gj` command

```
gj method FILE.met              show a method's steps
gj workspace FOLDER             devices, worktables, methods
gj check FOLDER                 read every workspace below FOLDER
gj run FILE.met [--real-time]   simulate a method (MM4-style log)
gj run-all FOLDER               simulate every method
gj compat FILE.met [--workspace WS] [--program-data DIR] [--fix NEW.met ...]
                                will MM4 open it here? which steps are affected?
gj compat-all WS [--against WS2]
gj config-diff WS1 WS2          compare two instruments' Lynx.config
gj lynx show|check WS           a workspace's instrument configuration
gj lynx add-tool WS --from CONFIG --tool NAME[=NEW] --out COPY
gj lynx add-labware COPY --from LIST.config --name NAME
gj deploy COPY... --to MM4/Workspaces
gj export FILE.met              the method as a plain-text recipe
gj build R.recipe --workspace WS
                                a method from a recipe
gj use-tool FILE.met --from 96ST --to 96SV [--remove-unconverted]
                                move a method's steps to another head
gj lynx set WS --component NAME --set Tag=Value
gj lynx remove WS --component NAME
gj make-checks WS --out DIR     MM4 methods that test the runner's rules
gj remote --host H state|last|get|set|start|stop|watch
                                talk to a running MM4
gj mcp                          the MCP server, on stdin/stdout
```

Workspace changes are always made in copies; `gj deploy` only writes folders gj
made and moves old ones aside instead of deleting them.

## Running and expressions

`gj run FILE.met` simulates in virtual time. `gj run FILE.met --real-time`
runs on the wall clock (devices still simulated): a Wait really waits, and
pressing **Return** skips the wait in progress (the log says it was skipped
and after how long).

Wherever a step takes a variable (`DurationVariable`, `heightVariable`,
`ValueVariable`, Loop variables, …) Green Jeans also takes an expression:
variable names, numbers, `+ - * / % ^`, parentheses, and `min max round
floor ceil abs sqrt` — e.g. `Col_Sample + 1`, `max(Height, 10)`,
`round(Volume * 1.05, 1)`. The Expression command takes the same. MM4 only
takes a variable's name in those fields, so `gj compat` warns about
expressions there.

## Recipes: methods as text

A recipe is a method in plain text, for writing methods by hand or by script,
reviewing them and keeping them in git:

```
# Green Jeans recipe 1
description = "Transfer with 96SV tips"

7. Set Tip Type(96SV) @Lynx
    tipTypeName = DDX-96-1250F
14. Begin Loop @Logic
  15. Aspirate(96SV) @Lynx
      height = 70
      motionProfileName = Mid Speed
  16. (off) Wait @Logic
      Duration = 5
19. Loop Until @Logic
```

- One `Command @Device` line per step; the lines under it set parameters,
  `key = value`. Parameters not given keep their usual value (learned from
  real methods, as **Add step** does); `- key` removes one.
- Step numbers and indentation are only for reading: add, move and delete
  steps freely. `(off)` disables a step. `#` starts a comment.
- A misspelt parameter or device is an error naming the line. A parameter the
  command doesn't have needs its type: `key [String] = …`.
- `"…"` quotes values with spaces at the ends, empty values, or ones starting
  with a quote; `null` is no value.
- `user-permission = true` sets MM4's "User Permission Level" flag, which
  MM4 needs to start the method remotely (also a checkbox in the app);
  `sub-method-only = true` marks a method that only runs inside another.
- `base = NAME.base.met` names a method file holding the worktable layout and
  settings (its steps are ignored); without it the method starts empty.

```bash
gj export METHOD.met [--full] [--out R.recipe]   # write NAME.recipe (and NAME.base.met)
gj build R.recipe --workspace WS [--out NEW.met] [--check]
```

`gj export` checks that the recipe builds back to the same method before
writing it (every method we have does). `--full` writes every parameter, so the
recipe doesn't depend on the usual values learned from your methods. See
`examples/hello.recipe`.

## Running methods in MM4 remotely

MM4 has a remote API (TCP/JSON, documented by Dynamic Devices as "MethodManager
4 Raw TCP/IP Socket Communication API"); switch MM4's TCP server on (default
port 47000). Then from any machine on its network:

```bash
gj remote --host LYNX-PC state                 # workspace, mode, devices, running method
gj remote --host LYNX-PC last                  # how the last method ended
gj remote --host LYNX-PC get Col_Sample        # read a variable
GJ_MM4_PASSWORD=… gj remote --host LYNX-PC start "IMCStips_1mL gj fixed" --yes --follow
GJ_MM4_PASSWORD=… gj remote --host LYNX-PC stop --yes
```

Reading needs nothing. Starting, stopping, setting variables and clearing
errors need `--yes` and MM4's remote password (from `GJ_MM4_PASSWORD` or
`--password-stdin`; never stored). MM4 itself also requires: a workspace
loaded, devices initialized, execution (not Test) mode, user level "User",
E-stop clear, and the method's "User Permission Level" flag. `--follow`
listens for MM4's notifications and prints progress until the method ends.
The `mm4-remote` crate is the client.

In the app, **MM4 ●** in the top bar shows what MM4 is doing (green ready or
running, amber Test mode / paused / waiting for someone, red E-stop, error
pause or unreachable); click it for the panel: workspace, worktables, state,
the running method and step, the last run, checked every 5 s. Read-only.
`green-jeans --mm4 HOST[:PORT]` opens it at start.

## Agents (MCP)

`gj mcp` offers `open_workspace`, `list_methods`, `read_method`,
`list_commands`, `describe_command`, `new_method`, `open_method`, `add_step`,
`set_params`, `remove_step`, `set_enabled`, `check_method`, `simulate_method`,
`save_method`, and `method_as_recipe` / `recipe_to_draft` to read and write a
whole method as a recipe. Steps are built from templates learned from real methods,
so they have the command ids and parameters MM4 expects.

Claude Code:

```bash
claude mcp add --scope user green-jeans -- gj mcp
```

## Building

```bash
cargo build --release
cargo test
```

Tests that read real MM4 workspaces skip themselves when that data isn't present.
