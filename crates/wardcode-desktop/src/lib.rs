//! WardCode desktop app placeholder (Tauri + React is added in stage 7).

/// Name of this module.
pub const MODULE: &str = "wardcode-desktop";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_name_is_set() {
        assert_eq!(MODULE, "wardcode-desktop");
    }
}
