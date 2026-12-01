//! What the platform keeps besides identity: the IAM records.
//!
//! * the records ([`Group`], [`ServiceAccount`]…);
//! * the persistence port [`PlatformRepository`].
//!
//! No HTTP or SQL: the Postgres adapter lives in `infrastructure`, the routes
//! in `api`, and the use cases in `application`.

mod iam;
mod repository;

pub use crate::iam::{
    Group, GroupFields, GroupMember, MintedToken, NewServiceAccount, PrincipalKind, ServiceAccount,
    TokenMint, UserAccess,
};
pub use repository::{PlatformRepository, RepositoryError};
