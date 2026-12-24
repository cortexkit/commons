//! Wire contract of the `session-description/v1` capability: what a live
//! session is, as the module that started it tells it.
//!
//! `CONTRACT.md` is normative. The answer is for display and for choosing a
//! rule, never proof of who is calling. Requests are closed; a reader of an
//! answer ignores members it doesn't know. No transport is supplied here.

#![forbid(unsafe_code)]

pub mod description;
pub mod errors;
pub mod request;
#[cfg(any(test, feature = "test-vectors"))]
pub mod vectors;

pub use description::{
    role_kind, Agent, Program, Project, Role, Session, SessionDescription, StepTransform,
    Subscription,
};
pub use errors::Refusal;
pub use request::{DescribeRequest, Scope};

/// The capability's name without its version.
pub const CAPABILITY: &str = "session-description";
/// The only major this crate defines.
pub const VERSION: &str = "v1";
/// The string an owner lists in its manifest's `capabilities.provides`.
pub const PROVIDES: &str = "session-description/v1";

/// Names of the ops, as the `method` of the request that carries them.
pub mod ops {
    /// Describe one live session. Required.
    pub const SESSION_DESCRIBE: &str = "session.describe";
}

/// Ops every module that provides `session-description/v1` serves.
pub const REQUIRED_OPS: &[&str] = &[ops::SESSION_DESCRIBE];

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
