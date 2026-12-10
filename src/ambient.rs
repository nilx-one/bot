// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

//! Native text-client adapter for shared Core animal simulation.
//!
//! The caller must hold a verified product session, an authorized observation
//! scope and an externally committed assignment. Telegram IDs cannot grant
//! simulation authority. This module does not register presence, elect owners
//! or introduce an independent generator.

use nilxone_procedural_map::{
    patrol::PatrolPosition,
    runtime::AnimalRuntime,
    simulation::{Assignment, AssignmentOutcome, FinalSnapshot},
    sync::{MAX_PEER_SNAPSHOT_BYTES, PeerSnapshotError, Update, encode_peer_snapshot},
};

/// One animal belonging to an authorized observation scope.
pub struct TextAnimal {
    runtime: AnimalRuntime,
}

impl TextAnimal {
    pub fn new(runtime: AnimalRuntime) -> Self {
        Self { runtime }
    }

    /// Advance the shared runtime using a host monotonic timestamp. Only the
    /// committed simulator can produce a snapshot.
    pub fn tick(&mut self, now_ms: u64) -> Result<Option<String>, PeerSnapshotError> {
        self.runtime
            .tick(now_ms)
            .as_ref()
            .map(encode_peer_snapshot)
            .transpose()
    }

    /// Receive from an authenticated peer already authorized for this world
    /// and interest scope. Preserve the full Core wire text and u64 precision.
    pub fn receive(&mut self, sender: u64, wire: &str) -> bool {
        if wire.len() > MAX_PEER_SNAPSHOT_BYTES {
            return false;
        }
        let Ok(update) = serde_json::from_str::<Update<u64>>(wire) else {
            return false;
        };
        self.runtime.receive(sender, &update)
    }

    /// Apply an externally committed handoff. A chat update cannot call this
    /// as authority. The outgoing owner's final snapshot is optional.
    pub fn assign(
        &mut self,
        assignment: Assignment,
        final_snapshot: Option<FinalSnapshot<u64>>,
    ) -> AssignmentOutcome {
        self.runtime.assign(assignment, final_snapshot)
    }

    /// Text projection only, not evidence of an interaction or presence.
    pub fn observation(&self) -> Option<&'static str> {
        self.runtime.state().assignment().simulator?;
        Some(match self.runtime.position() {
            PatrolPosition::Resting { .. } => "Поруч відпочиває тварина.",
            PatrolPosition::Walking { .. } => "Поруч рухається тварина.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nilxone_procedural_map::{patrol::Patrol, simulation::EntityState};

    fn animal(id: u64, assignment: Assignment) -> TextAnimal {
        let patrol = Patrol::new(&["8c1e6384a7591ff", "8c1e6384a7593ff"], 1000, 200).unwrap();
        TextAnimal::new(AnimalRuntime::new(
            "world".into(),
            "animal:1".into(),
            id,
            patrol,
            EntityState::new(assignment, 0),
        ))
    }

    #[test]
    fn text_host_can_observe_and_take_over() {
        let first = Assignment {
            epoch: 1,
            simulator: Some(1),
        };
        let mut a = animal(1, first);
        let mut b = animal(2, first);
        assert!(a.tick(100).unwrap().is_none());
        assert!(b.tick(100).unwrap().is_none());
        let wire = a.tick(450).unwrap().unwrap();
        assert!(!b.receive(99, &wire));
        assert!(b.receive(1, &wire));
        assert!(!b.receive(1, &wire));
        assert_eq!(a.observation(), b.observation());

        let next = Assignment {
            epoch: 2,
            simulator: Some(2),
        };
        assert_eq!(a.assign(next, None), AssignmentOutcome::Applied);
        assert_eq!(b.assign(next, None), AssignmentOutcome::Applied);
        assert!(a.tick(500).unwrap().is_none());
        assert!(b.tick(900).unwrap().is_none());
        let wire = b.tick(1000).unwrap().unwrap();
        assert!(a.receive(2, &wire));
        assert_eq!(a.observation(), b.observation());

        let inactive = Assignment {
            epoch: 3,
            simulator: None,
        };
        assert_eq!(b.assign(inactive, None), AssignmentOutcome::Applied);
        assert!(b.tick(2000).unwrap().is_none());
        assert_eq!(b.observation(), None);
    }
}
