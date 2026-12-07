//! Who speaks next (D-034): fixed rules that follow the acceptance flow, instead of
//! a model request before every turn.

use wardcode_sandbox::Role;

/// What the rules look at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnState {
    /// The human wrote in the chat and the Boss has not answered yet.
    pub human_waiting: bool,
    /// Who had the last turn.
    pub last: Option<Role>,
    /// The last turn was only text, no tool calls.
    pub last_text_only: bool,
    pub open_findings: bool,
    pub test_set: bool,
    pub test_approved: bool,
    /// A submitted task Security has not looked at yet.
    pub submitted_unreviewed: bool,
    /// A submitted task Security has looked at: the Boss decides.
    pub submitted_reviewed: bool,
    /// A task waiting for the Worker.
    pub pending: bool,
}

/// The next speaker. In order:
/// 1. the human wrote → Boss;
/// 2. an agent only talked (no tools) → Boss steers;
/// 3. a task was submitted → Security attacks it;
/// 4. an open finding → Worker fixes it, then Security checks the fix;
/// 5. a test command waits for approval → Boss;
/// 6. Security reviewed a submitted task → Boss accepts or rejects (but not again
///    right after a Boss turn that only talked: that would loop);
/// 7. a task is waiting → Worker;
/// 8. otherwise → Boss.
pub fn next_speaker(s: &TurnState) -> Role {
    if s.human_waiting {
        return Role::Boss;
    }
    if s.last_text_only && s.last.is_some_and(|r| r != Role::Boss) {
        return Role::Boss;
    }
    if s.submitted_unreviewed {
        return Role::Security;
    }
    if s.open_findings {
        return if s.last == Some(Role::Worker) { Role::Security } else { Role::Worker };
    }
    if s.test_set && !s.test_approved && s.last != Some(Role::Boss) {
        return Role::Boss;
    }
    let boss_just_talked = s.last == Some(Role::Boss) && s.last_text_only;
    if s.submitted_reviewed && !boss_just_talked {
        return Role::Boss;
    }
    if s.pending {
        return Role::Worker;
    }
    Role::Boss
}
