//! An in-memory forge for the worktree service's tests.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::agent::forge::{
    ChangeRequest, ChangeRequestState, Feedback, Forge, ForgeError, ForgeKind, Forges,
    NewChangeRequest, Project, Unavailable,
};

#[derive(Default)]
pub struct FakeForge {
    pub pulls: Mutex<Vec<(Project, ChangeRequest)>>,
    pub created: Mutex<Vec<NewChangeRequest>>,
    /// Feedback by pull request number.
    pub feedback: Mutex<Vec<(u64, Feedback)>>,
    /// Job logs by job id.
    pub logs: Mutex<Vec<(u64, String)>>,
}

impl FakeForge {
    /// Put a pull request on the fake, as if someone opened it by hand.
    pub fn add(&self, project: &Project, pull: ChangeRequest) {
        self.pulls.lock().unwrap().push((project.clone(), pull));
    }

    pub fn add_feedback(&self, number: u64, item: Feedback) {
        self.feedback.lock().unwrap().push((number, item));
    }

    pub fn set_state(&self, number: u64, state: ChangeRequestState) {
        for (_, pull) in self.pulls.lock().unwrap().iter_mut() {
            if pull.number == number {
                pull.state = state;
            }
        }
    }
}

#[async_trait]
impl Forge for FakeForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    async fn find_open(
        &self,
        project: &Project,
        source: &str,
    ) -> Result<Option<ChangeRequest>, ForgeError> {
        Ok(self
            .pulls
            .lock()
            .unwrap()
            .iter()
            .find(|(at, pull)| at == project && pull.source == source && pull.state.is_open())
            .map(|(_, pull)| pull.clone()))
    }

    async fn create(
        &self,
        project: &Project,
        new: NewChangeRequest,
    ) -> Result<ChangeRequest, ForgeError> {
        let mut pulls = self.pulls.lock().unwrap();
        let number = 100 + pulls.len() as u64 + 1;
        let pull = ChangeRequest {
            number,
            url: format!("https://{}/{}/pull/{number}", project.host, project.path),
            state: if new.draft {
                ChangeRequestState::Draft
            } else {
                ChangeRequestState::Open
            },
            source: new.source.clone(),
            target: new.target.clone(),
            title: new.title.clone(),
        };
        pulls.push((project.clone(), pull.clone()));
        self.created.lock().unwrap().push(new);
        Ok(pull)
    }

    async fn get(&self, project: &Project, number: u64) -> Result<ChangeRequest, ForgeError> {
        self.pulls
            .lock()
            .unwrap()
            .iter()
            .find(|(at, pull)| at == project && pull.number == number)
            .map(|(_, pull)| pull.clone())
            .ok_or_else(|| ForgeError::NotFound(format!("#{number}")))
    }

    async fn feedback(&self, _project: &Project, number: u64) -> Result<Vec<Feedback>, ForgeError> {
        Ok(self
            .feedback
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| *at == number)
            .map(|(_, item)| item.clone())
            .collect())
    }

    async fn check_log(&self, _project: &Project, job: u64) -> Result<String, ForgeError> {
        self.logs
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| *id == job)
            .map(|(_, log)| log.clone())
            .ok_or_else(|| ForgeError::NotFound(format!("job {job}")))
    }
}

/// Connects every host to one fake, or refuses every host.
pub struct FakeForges {
    pub forge: Arc<FakeForge>,
    pub unavailable: Option<Unavailable>,
}

impl FakeForges {
    pub fn new() -> Self {
        Self {
            forge: Arc::new(FakeForge::default()),
            unavailable: None,
        }
    }
}

impl Default for FakeForges {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Forges for FakeForges {
    async fn connect(&self, _host: &str) -> Result<Arc<dyn Forge>, Unavailable> {
        match &self.unavailable {
            Some(unavailable) => Err(unavailable.clone()),
            None => Ok(Arc::clone(&self.forge) as Arc<dyn Forge>),
        }
    }
}
