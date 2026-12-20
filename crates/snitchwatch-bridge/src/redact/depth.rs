//! Nesting caps for stage 3 (issue #485, M3). STUB.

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

/// Three independent counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthBudget {
    wrapper: u8,
    shell: u8,
    rescan: u8,
}

impl DepthBudget {
    pub fn new() -> Self {
        Self { wrapper: MAX_WRAPPER_DEPTH, shell: MAX_SHELL_DEPTH, rescan: MAX_RESCAN_DEPTH }
    }
    pub fn remaining(&self, scope: Scope) -> u8 {
        match scope {
            Scope::Wrapper => self.wrapper,
            Scope::Shell => self.shell,
            Scope::Rescan => self.rescan,
        }
    }
    pub fn enter_wrapper(self) -> Result<Self, CapHit> {
        Ok(self)
    }
    pub fn enter_shell(self) -> Result<Self, CapHit> {
        Ok(self)
    }
    pub fn enter_rescan(self) -> Result<Self, CapHit> {
        Ok(self)
    }
}

impl Default for DepthBudget {
    fn default() -> Self {
        Self::new()
    }
}
