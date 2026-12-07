//! Model routing (D-032): a strong model for hard work and a fast one for simple
//! work, both chosen by the owner. The Boss marks each task easy or hard.

use wardcode_sandbox::Role;

use crate::RoleModels;

/// The owner's two models. Agents in `pinned` keep the model chosen for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routing {
    pub strong: String,
    pub fast: String,
    pub pinned: Vec<Role>,
}

/// What a model request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// An agent's turn; `hard_task` is the estimate of the task being worked on.
    Turn { hard_task: bool },
}

/// Which tier a routed request uses, for the chat line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Strong,
    Fast,
}

impl Tier {
    pub fn id(self) -> &'static str {
        match self {
            Tier::Strong => "strong",
            Tier::Fast => "fast",
        }
    }
}

/// The model for `role` doing `purpose`, and the tier when routing decided it.
pub fn pick(routing: Option<&Routing>, models: &RoleModels, role: Role, purpose: Purpose) -> (String, Option<Tier>) {
    let own = match role {
        Role::Boss => &models.boss,
        Role::Worker => &models.worker,
        Role::Security => &models.security,
    };
    let Some(r) = routing else { return (own.clone(), None) };
    if r.pinned.contains(&role) {
        return (own.clone(), None);
    }
    let tier = match (purpose, role) {
        (Purpose::Turn { hard_task: false }, Role::Worker) => Tier::Fast,
        _ => Tier::Strong,
    };
    let model = match tier {
        Tier::Strong => r.strong.clone(),
        Tier::Fast => r.fast.clone(),
    };
    (model, Some(tier))
}
