//! Raft로 복제되는 Orbivisor 리소스 저장소.

mod bridge;
pub mod change;
mod cluster;
mod exclusive;
mod folders;
mod follow;
mod health;
mod history;
mod hosts;
pub mod join_peers;
mod leader;
mod lease;
pub mod links;
mod log_store;
pub mod memnet;
pub mod metering;
pub mod recheck;
pub mod recover;
mod replica;
pub mod restore;
mod roles;
mod secrets;
mod shares;
mod state_machine;
pub mod store;
pub mod twonode;
pub mod types;
mod vip;
mod voters;
pub mod watch;
mod writer;

pub use bridge::LeaderBridge;
pub use change::ChangeContext;
pub use cluster::{Cluster, ClusterConfig, ClusterError, DB_FILE, Members, Typed};
pub use follow::{FollowClient, FollowFrame, FollowGate, NodeRole, PROGRESS_INTERVAL};
pub use health::{QUORUM_ACK_MAX, RaftHealth};
pub use history::HistoryTotals;
pub use leader::{CATCH_UP_TIMEOUT, Forwarder, LeaderError};
pub use lease::{Leases, LoadReport, MAX_LEASE_CHECKS};
pub use links::{Failure, LINK_DEAD_AFTER, LINK_RETRY, LinkBook, LinkSelector, Pick};
pub use log_store::LogStore;
pub use roles::{RoleKeeper, RoleKeeperConfig};
pub use state_machine::StateMachine;
pub use types::OrbNode;
pub use vip::{VipLeases, VipRenewal};
pub use voters::{
    MULTI_LINK, OBSERVER, STANDBY_LEARNERS, VOTER_LIMIT, VoterKeeper, VoterKeeperConfig,
    ZONE_LABEL, leader_manages_voters,
};
