# logicorgy

An MCP server for Logic Pro on macOS. With it, an AI assistant can work in your open project: tracks, regions, the mixer,
plug-ins, tempo and markers, audio and MIDI import, bounce and export.

It controls Logic through macOS Accessibility, so Logic has to be running on the same Mac.

## Requirements

- Logic Pro with its interface in English. Tested on Logic Pro 13.0.1 and macOS 27.3.
- Rust, installed with rustup, and the Xcode Command Line Tools.
- Accessibility permission for the app that starts the server: your terminal or your MCP client. It is in System Settings >
  Privacy & Security > Accessibility.

## Build

In the project folder:

```sh
./install.sh
./target/release/logic-mcp-rs --check
```

`install.sh` builds the server and copies its templates to a data folder, whose path it prints. `--check` shows whether the
permission is given, which Logic it found and whether a project is open.

## Connect

Add the server to your MCP client's configuration, with the full path to the binary:

```json
{
  "mcpServers": {
    "logic": { "command": "/full/path/to/target/release/logic-mcp-rs" }
  }
}
```

## Use

There is one tool, `logic`, which takes a `command` and its `params`. `help` lists all 91 commands or explains one. You can
also call it from the terminal:

```sh
./target/release/logic-mcp-rs --call '{"command": "help"}'
./target/release/logic-mcp-rs --call '{"command": "help", "params": {"command": "bounce"}}'
```

After a change the server reads the result back from Logic. `verified: true` means Logic showed what was expected.

## Limits

- Commands that change the project need `confirmed: true`. The assistant sends it itself, so set your client to ask you
  before it calls the tool if you want the last word.
- The server does not answer Logic's dialogs on its own. It returns their text and waits for a decision.
- The screen must be unlocked. Some commands bring Logic to the front for a moment.
- Only what Logic exposes to Accessibility can be reached. For example, an Output slot set to "No Output" has to be changed
  by hand.
- A Logic update can break commands. Run `compat` after one: it changes nothing and lists the commands at risk.

## Tests

```sh
cargo test
python3 tests/live.py
```

`cargo test` does not need Logic. `live.py` runs the commands in Logic for about 7 minutes, in a project it creates in
`~/Music/Logic/MCP Live Tests`. Close your own project first and leave the Mac alone while it runs.

## License

MIT, see [LICENSE](LICENSE).
