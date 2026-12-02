//! Canonical Runtime Project admission for explicitly enrolled Agent Tasks.
//! The local lane orders enrollment against this Runtime's concurrent calls.
//! It is not a cross-process or arbitrary external-writer exclusion mechanism.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

#[derive(Default)]
pub(crate) struct ProjectAttemptAdmissionLanes {
    projects: Mutex<BTreeMap<String, Weak<RwLock<()>>>>,
}

pub(crate) enum ProjectAttemptAdmissionPermit {
    Ordinary { _guard: OwnedRwLockReadGuard<()> },
    Scoped { _guard: OwnedRwLockWriteGuard<()> },
}

impl ProjectAttemptAdmissionLanes {
    fn lane(&self, project: &str) -> Arc<RwLock<()>> {
        let mut projects = self.projects.lock().unwrap_or_else(|e| e.into_inner());
        projects.retain(|_, lane| lane.strong_count() > 0);
        if let Some(lane) = projects.get(project).and_then(Weak::upgrade) {
            return lane;
        }
        let lane = Arc::new(RwLock::new(()));
        projects.insert(project.to_owned(), Arc::downgrade(&lane));
        lane
    }

    // Never wait while a composite call might already hold a shared lane.
    // Ordinary unprotected calls retain concurrent execution. Enrollment
    // and scoped calls must obtain exclusivity before consulting the Store.
    pub(crate) fn try_acquire(
        &self,
        project: &str,
        scoped: bool,
    ) -> Option<ProjectAttemptAdmissionPermit> {
        let lane = self.lane(project);
        if scoped {
            lane.try_write_owned()
                .ok()
                .map(|guard| ProjectAttemptAdmissionPermit::Scoped { _guard: guard })
        } else {
            lane.try_read_owned()
                .ok()
                .map(|guard| ProjectAttemptAdmissionPermit::Ordinary { _guard: guard })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enrollment_and_ordinary_effects_cannot_enter_same_lane_concurrently() {
        let lanes = ProjectAttemptAdmissionLanes::default();
        let first = lanes.try_acquire("project-a", false).unwrap();
        let second = lanes.try_acquire("project-a", false).unwrap();
        assert!(lanes.try_acquire("project-a", true).is_none());
        assert!(lanes.try_acquire("project-b", true).is_some());
        drop((first, second));
        let scoped = lanes.try_acquire("project-a", true).unwrap();
        assert!(lanes.try_acquire("project-a", false).is_none());
        assert!(lanes.try_acquire("project-a", true).is_none());
        drop(scoped);
        assert!(lanes.try_acquire("project-a", false).is_some());
    }
}
