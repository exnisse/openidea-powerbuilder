# OpenIDEA PowerBuilder Plugin

OpenIDEA plugin providing syntax highlighting, structure view (outline), and code folding for **PowerScript** and **DataWindow** files using OpenIDEA's `syntax-provider` WebAssembly component API (`wasm32-wasip2`).

Lexing rules are modeled after the grammars in [`pb-shrugged`](https://github.com/pb-shrugged):
- [`tree-sitter-powerscript`](https://github.com/pb-shrugged/tree-sitter-powerscript)
- [`tree-sitter-datawindow`](https://github.com/pb-shrugged/tree-sitter-datawindow)

## Supported Files

- **PowerScript** (`powerscript`): `.sra`, `.sru`, `.srw`, `.srm`, `.srs`, `.srf`, `.srj`, `.srq`
- **DataWindow** (`datawindow`): `.srd`

## Development

```sh
# Run unit tests
cargo test

# Build release WASM component
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/openidea_plugin_powerbuilder.wasm dist/plugin.wasm
```

## Installing in OpenIDEA

1. **Install from disk**: OpenIDEA › *Settings › Plugins › Install Plugin from Disk…* and select this folder.
2. **Or using `openidea-plugin` CLI**:
   ```sh
   cargo install --locked --git https://github.com/l0ng-ai/openidea ide-host --bin openidea-plugin
   openidea-plugin check
   openidea-plugin link
   ```
   Then reload in *Settings › Plugins › Reload*.
