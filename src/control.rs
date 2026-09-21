use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Owner {
    Manual,
    Agent,
    Paused,
}

#[derive(Debug)]
pub struct Control {
    owner: Owner,
    epoch: u64,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            owner: Owner::Paused,
            epoch: 0,
        }
    }
}

impl Control {
    pub fn transition(&mut self, owner: Owner) -> u64 {
        self.epoch = self.epoch.checked_add(1).expect("control epoch exhausted");
        self.owner = owner;
        self.epoch
    }
    pub fn accepts(&self, owner: Owner, epoch: u64) -> bool {
        owner != Owner::Paused && self.owner == owner && self.epoch == epoch
    }
    pub fn owner(&self) -> Owner {
        self.owner
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn takeover_and_pause_revoke_in_flight_authority() {
        let mut control = Control::default();
        let agent_epoch = control.transition(Owner::Agent);
        assert!(control.accepts(Owner::Agent, agent_epoch));
        let user_epoch = control.transition(Owner::Manual);
        assert!(!control.accepts(Owner::Agent, agent_epoch));
        assert!(control.accepts(Owner::Manual, user_epoch));
        control.transition(Owner::Paused);
        assert!(!control.accepts(Owner::Manual, user_epoch));
        let new_agent_epoch = control.transition(Owner::Agent);
        assert!(!control.accepts(Owner::Agent, agent_epoch));
        assert!(control.accepts(Owner::Agent, new_agent_epoch));
    }
}
