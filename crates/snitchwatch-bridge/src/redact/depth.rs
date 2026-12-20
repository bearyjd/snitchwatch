//! Nesting caps for stage 3 (issue #485, M3).
//!
//! Three independent counters: wrapper depth, shell-string depth and the depth
//! of the leftover-whitespace rescan. Entering one scope spends only its own
//! counter, so an ordinary leftover element (`watch 'curl -u me:S3cret x'`)
//! never comes near a cap and a long chain of one kind cannot starve the
//! others. Hitting a cap means: scan the words of the over-deep string only
//! with every stage 6 row (never the whole argv). The stage 3 splitter that
//! consumes this type lands in C06-1b.

/// Wrapper nesting cap.
pub const MAX_WRAPPER_DEPTH: u8 = 4;
/// Shell-string nesting cap.
pub const MAX_SHELL_DEPTH: u8 = 3;
/// Leftover-whitespace rescan cap.
pub const MAX_RESCAN_DEPTH: u8 = 2;

/// Which counter ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Wrapper,
    Shell,
    Rescan,
}

/// A cap was hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapHit {
    pub scope: Scope,
}

/// Three independent counters, each counting down from its cap. `Copy`: a
/// child budget is a new value, so a recursion cannot forget to decrement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthBudget {
    wrapper: u8,
    shell: u8,
    rescan: u8,
}

impl DepthBudget {
    /// Every counter at its cap.
    pub fn new() -> Self {
        Self {
            wrapper: MAX_WRAPPER_DEPTH,
            shell: MAX_SHELL_DEPTH,
            rescan: MAX_RESCAN_DEPTH,
        }
    }
    /// Levels left in `scope`.
    pub fn remaining(&self, scope: Scope) -> u8 {
        match scope {
            Scope::Wrapper => self.wrapper,
            Scope::Shell => self.shell,
            Scope::Rescan => self.rescan,
        }
    }
    /// Enter a wrapper (`sudo`, `env`, ...): the child budget, or the cap hit.
    pub fn enter_wrapper(self) -> Result<Self, CapHit> {
        match self.wrapper.checked_sub(1) {
            Some(wrapper) => Ok(Self { wrapper, ..self }),
            None => Err(CapHit {
                scope: Scope::Wrapper,
            }),
        }
    }
    /// Enter a shell command string (`sh -c STRING`).
    pub fn enter_shell(self) -> Result<Self, CapHit> {
        match self.shell.checked_sub(1) {
            Some(shell) => Ok(Self { shell, ..self }),
            None => Err(CapHit {
                scope: Scope::Shell,
            }),
        }
    }
    /// Enter the rescan of a leftover element that contains whitespace.
    pub fn enter_rescan(self) -> Result<Self, CapHit> {
        match self.rescan.checked_sub(1) {
            Some(rescan) => Ok(Self { rescan, ..self }),
            None => Err(CapHit {
                scope: Scope::Rescan,
            }),
        }
    }
}

impl Default for DepthBudget {
    fn default() -> Self {
        Self::new()
    }
}
