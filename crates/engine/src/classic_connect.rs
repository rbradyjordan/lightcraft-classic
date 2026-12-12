//! LightCraft Classic's Connector Home: adding the connector to an assistant app with a click.
//!
//! The connector is `lightcraft-cli mcp` beside the app's program. Claude Desktop and Claude Code each keep their
//! MCP servers in a JSON file; "Connect" adds a `lightcraft-classic` entry there (the file is parsed, one key is
//! set, a copy of the old file is kept beside it, and a file that doesn't parse is left alone). Any other
//! assistant that speaks MCP takes the same command, which the window copies to the clipboard.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

/// The name the connector goes by in an assistant's list.
pub const NAME: &str = "lightcraft-classic";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    ClaudeDesktop,
    ClaudeCode,
}

impl Client {
    pub const ALL: [Client; 2] = [Client::ClaudeDesktop, Client::ClaudeCode];

    pub fn title(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "Claude",
            Client::ClaudeCode => "Claude Code",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Client::ClaudeDesktop => "The Claude app on this Mac. After connecting, quit and reopen Claude; LightCraft Classic then appears among its tools.",
            Client::ClaudeCode => "Claude in the terminal and in the Claude app's Code tab. New sessions see the connector and its skill.",
        }
    }

    fn file(self) -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(match self {
            Client::ClaudeDesktop => home.join("Library/Application Support/Claude/claude_desktop_config.json"),
            Client::ClaudeCode => home.join(".claude.json"),
        })
    }

    /// Whether the assistant is installed here (its settings folder or file exists).
    pub fn present(self) -> bool {
        match self {
            Client::ClaudeDesktop => self.file().and_then(|f| f.parent().map(|d| d.is_dir())).unwrap_or(false),
            Client::ClaudeCode => self.file().is_some_and(|f| f.is_file()),
        }
    }

    /// Whether its list has the connector, pointing at this app's CLI.
    pub fn connected(self) -> bool {
        let Some(cli) = cli() else { return false };
        self.file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| v["mcpServers"][NAME]["command"].as_str() == Some(cli.to_string_lossy().as_ref()))
    }

    /// Add the connector to its list.
    pub fn connect(self) -> Result<(), String> {
        let cli = cli().ok_or("the connector program (lightcraft-cli) isn't beside this app")?;
        let file = self.file().ok_or("no home folder")?;
        let mut root: Map<String, Value> = match std::fs::read(&file) {
            Ok(bytes) if !bytes.iter().all(u8::is_ascii_whitespace) => match serde_json::from_slice(&bytes) {
                Ok(Value::Object(m)) => m,
                _ => return Err(format!("{} isn't readable as settings, so it was left alone", file.display())),
            },
            Ok(_) => Map::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Err(e) => return Err(format!("couldn't read {}: {e}", file.display())),
        };
        if file.is_file() {
            let _ = std::fs::copy(&file, file.with_extension("json.before-lightcraft"));
        }
        let servers = root.entry("mcpServers").or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(servers) = servers else { return Err(format!("{} has an unexpected mcpServers entry, so it was left alone", file.display())) };
        servers.insert(NAME.into(), entry(&cli, self == Client::ClaudeCode));
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
        let tmp = file.with_extension("json.lightcraft-tmp");
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &file)).map_err(|e| format!("couldn't save {}: {e}", file.display()))
    }
}

fn entry(cli: &std::path::Path, typed: bool) -> Value {
    let mut v = json!({"command": cli.to_string_lossy(), "args": ["mcp"]});
    if typed {
        v["type"] = json!("stdio");
        v["env"] = json!({});
    }
    v
}

/// The connector program: `lightcraft-cli` beside this program.
pub fn cli() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join("lightcraft-cli");
    p.is_file().then_some(p)
}

/// What another assistant needs: the MCP server entry, as its settings usually take it.
pub fn snippet() -> String {
    let cli = cli().unwrap_or_else(|| PathBuf::from("/Applications/LightCraft Classic.app/Contents/MacOS/lightcraft-cli"));
    serde_json::to_string_pretty(&json!({"mcpServers": {NAME: entry(&cli, false)}})).unwrap_or_default()
}
