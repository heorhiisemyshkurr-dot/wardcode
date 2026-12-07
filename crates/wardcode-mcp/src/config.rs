//! What the owner configured: which servers exist and which roles may use them.

use wardcode_sandbox::Role;

/// Every MCP tool name starts with this, so routing never has to guess.
pub const PREFIX: &str = "mcp__";

/// The name an agent calls: `mcp__<server>__<tool>`.
///
/// The same convention Claude Code uses. A built-in tool can never be shadowed, and
/// a line in the call log reads plainly.
pub fn tool_name(server: &str, tool: &str) -> String {
    format!("{PREFIX}{server}__{tool}")
}

/// Split a full name back into server and tool. `None` if it is not an MCP name.
///
/// The server name is everything up to the first `__`, so a tool whose own name
/// contains `__` survives the round trip.
pub fn parse_tool_name(full: &str) -> Option<(&str, &str)> {
    let rest = full.strip_prefix(PREFIX)?;
    let (server, tool) = rest.split_once("__")?;
    if server.is_empty() || tool.is_empty() { None } else { Some((server, tool)) }
}

/// One external MCP server, as the owner set it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    /// Short name the owner chose; appears in every tool name, so no `__` in it.
    pub name: String,
    /// The program to run. The server runs on the host, never in a container.
    pub command: String,
    pub args: Vec<String>,
    /// Environment variable the secret is passed in, if the server needs one. The
    /// secret itself lives in the credentials table under `mcp:<name>` and is only
    /// ever shown through `mask_key`.
    pub secret_env: Option<String>,
    /// Roles the owner granted this server. Empty means nobody.
    pub roles: Vec<Role>,
    /// Whether the granted roles may call tools that change something outside.
    /// `false` leaves them read-only tools.
    pub write_ok: bool,
}

impl McpServerConfig {
    /// A server with no grants and no secret: the safe starting point.
    pub fn new(name: impl Into<String>, command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            args,
            secret_env: None,
            roles: vec![],
            write_ok: false,
        }
    }

    /// `true` if `role` was granted this server at all.
    pub fn allows(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }

    /// `true` if `role` may call a tool that changes something outside.
    ///
    /// Security never may, even when granted and even when the owner allowed writes
    /// for the server (owner's decision, 2026-12-02): its job is to find problems,
    /// not to change the outside world, and it is the one role whose output nobody
    /// reviews before it lands.
    pub fn may_write(&self, role: Role) -> bool {
        self.write_ok && self.allows(role) && role != Role::Security
    }

    /// Reject a name that would break tool naming or the log.
    pub fn check_name(name: &str) -> Result<(), String> {
        if name.is_empty() {
            return Err("a server needs a name".into());
        }
        if name.contains("__") {
            return Err(format!("server name {name} cannot contain `__`: it separates server from tool"));
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(format!("server name {name} may use only letters, digits, `-` and `_`"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        let full = tool_name("github", "create_issue");
        assert_eq!(full, "mcp__github__create_issue");
        assert_eq!(parse_tool_name(&full), Some(("github", "create_issue")));
    }

    #[test]
    fn a_tool_name_may_contain_the_separator() {
        let full = tool_name("db", "run__query");
        assert_eq!(parse_tool_name(&full), Some(("db", "run__query")));
    }

    #[test]
    fn built_in_tools_are_not_mcp_names() {
        for name in ["read_file", "run_command", "web_search", "mcp__", "mcp__github"] {
            assert_eq!(parse_tool_name(name), None, "{name} should not parse");
        }
    }

    #[test]
    fn a_role_sees_nothing_until_it_is_granted() {
        let mut c = McpServerConfig::new("github", "gh-mcp", vec![]);
        assert!(!c.allows(Role::Worker));
        c.roles.push(Role::Worker);
        assert!(c.allows(Role::Worker));
        assert!(!c.allows(Role::Boss));
    }

    #[test]
    fn writing_needs_both_the_grant_and_the_switch() {
        let mut c = McpServerConfig::new("github", "gh-mcp", vec![]);
        c.roles = vec![Role::Boss, Role::Worker];
        assert!(!c.may_write(Role::Boss), "write_ok is off by default");
        c.write_ok = true;
        assert!(c.may_write(Role::Boss));
        assert!(!c.may_write(Role::Security), "Security never writes outside");
    }

    #[test]
    fn security_stays_read_only_even_when_granted_everything() {
        let mut c = McpServerConfig::new("github", "gh-mcp", vec![]);
        c.roles = Role::ALL.to_vec();
        c.write_ok = true;
        assert!(c.allows(Role::Security));
        assert!(!c.may_write(Role::Security));
    }

    #[test]
    fn bad_names_are_refused() {
        assert!(McpServerConfig::check_name("github").is_ok());
        assert!(McpServerConfig::check_name("my-db_2").is_ok());
        assert!(McpServerConfig::check_name("").is_err());
        assert!(McpServerConfig::check_name("git__hub").is_err());
        assert!(McpServerConfig::check_name("my server").is_err());
    }
}
