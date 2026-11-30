//! The control catalog (`controls.toml`, compiled in) and how a pack's facts
//! decide what each control can say. A control never says more than its
//! ceiling, and says "not shown" when any fact it needs does not hold.

use serde::{Deserialize, Serialize};

use crate::limits::MAX_CONTROLS;

pub const CATALOG: &str = include_str!("../controls.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub framework: Vec<Framework>,
    pub control: Vec<Control>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Framework {
    pub id: String,
    pub name: String,
    pub source: String,
    pub human_sign_off: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub framework: String,
    pub id: String,
    pub requires: String,
    pub source: String,
    pub ceiling: Level,
    pub needs: Vec<Fact>,
    pub shows: String,
    pub does_not_show: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    NotShown,
    Partial,
    Supported,
}

impl Level {
    pub fn plain(self) -> &'static str {
        match self {
            Level::NotShown => "not shown",
            Level::Partial => "partly shown",
            Level::Supported => "shown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fact {
    EveryChangeVerified,
    NoConfigChange,
    ProducerKeyPinned,
    Countersigned,
    IndependentlyReRun,
    HumanApprovalRecorded,
    BehaviorClaims,
}

impl Fact {
    pub const ALL: [Fact; 7] = [
        Fact::EveryChangeVerified,
        Fact::NoConfigChange,
        Fact::ProducerKeyPinned,
        Fact::Countersigned,
        Fact::IndependentlyReRun,
        Fact::HumanApprovalRecorded,
        Fact::BehaviorClaims,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Fact::EveryChangeVerified => "every_change_verified",
            Fact::NoConfigChange => "no_config_change",
            Fact::ProducerKeyPinned => "producer_key_pinned",
            Fact::Countersigned => "countersigned",
            Fact::IndependentlyReRun => "independently_re_run",
            Fact::HumanApprovalRecorded => "human_approval_recorded",
            Fact::BehaviorClaims => "behavior_claims",
        }
    }

    pub fn plain(self) -> &'static str {
        match self {
            Fact::EveryChangeVerified => {
                "every change in the range has passing evidence on its exact code"
            }
            Fact::NoConfigChange => "no counted run flags a change to the check config",
            Fact::ProducerKeyPinned => {
                "the producer keys were pinned and every counted run used one"
            }
            Fact::Countersigned => "a ledger whose key you pinned countersigned every counted run",
            Fact::IndependentlyReRun => "the ledger re-ran every counted run itself",
            Fact::HumanApprovalRecorded => "a named person's approval of each change is recorded",
            Fact::BehaviorClaims => {
                "every passing run shows its change (a new claim's test failed on the old code and passes on the new), no claim's evidence says it is broken, and no kept claim holds for its old cases only unless other evidence such as a review clears it"
            }
        }
    }
}

/// The facts about one pack. The last three are false by construction until
/// vibecheck records them; they are listed so the pack says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    pub every_change_verified: bool,
    pub no_config_change: bool,
    pub producer_key_pinned: bool,
    pub behavior_claims: bool,
    pub countersigned: bool,
    pub independently_re_run: bool,
}

impl Facts {
    pub fn holds(&self, f: Fact) -> bool {
        match f {
            Fact::EveryChangeVerified => self.every_change_verified,
            Fact::NoConfigChange => self.no_config_change,
            Fact::ProducerKeyPinned => self.producer_key_pinned,
            Fact::BehaviorClaims => self.behavior_claims,
            Fact::Countersigned => self.countersigned,
            Fact::IndependentlyReRun => self.independently_re_run,
            Fact::HumanApprovalRecorded => false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Judged {
    pub framework: String,
    pub id: String,
    pub requires: String,
    pub source: String,
    pub level: Level,
    pub ceiling: Level,
    pub needs: Vec<Fact>,
    /// Facts this control needs that do not hold for this pack.
    pub missing: Vec<Fact>,
    pub shows: String,
    pub does_not_show: Vec<String>,
}

pub fn catalog() -> Result<Catalog, String> {
    let c: Catalog =
        toml::from_str(CATALOG).map_err(|e| format!("controls.toml is invalid: {e}"))?;
    if c.control.len() > MAX_CONTROLS {
        return Err(format!(
            "controls.toml has more than {MAX_CONTROLS} controls"
        ));
    }
    for ctl in &c.control {
        if !c.framework.iter().any(|f| f.id == ctl.framework) {
            return Err(format!(
                "control {:?} names unknown framework {:?}",
                ctl.id, ctl.framework
            ));
        }
        if ctl.does_not_show.is_empty() {
            return Err(format!(
                "control {:?} must say what it does not show",
                ctl.id
            ));
        }
    }
    Ok(c)
}

pub fn judge(c: &Catalog, facts: &Facts) -> Vec<Judged> {
    c.control
        .iter()
        .map(|ctl| {
            let missing: Vec<Fact> = ctl
                .needs
                .iter()
                .copied()
                .filter(|f| !facts.holds(*f))
                .collect();
            let level = if missing.is_empty() {
                ctl.ceiling
            } else {
                Level::NotShown
            };
            assert!(level <= ctl.ceiling);
            Judged {
                framework: ctl.framework.clone(),
                id: ctl.id.clone(),
                requires: ctl.requires.clone(),
                source: ctl.source.clone(),
                level,
                ceiling: ctl.ceiling,
                needs: ctl.needs.clone(),
                missing,
                shows: ctl.shows.clone(),
                does_not_show: ctl.does_not_show.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_parses_and_unbuilt_facts_cap_controls() {
        let c = catalog().unwrap();
        let all = Facts {
            every_change_verified: true,
            no_config_change: true,
            producer_key_pinned: true,
            behavior_claims: true,
            countersigned: true,
            independently_re_run: true,
        };
        for j in judge(&c, &all) {
            let ctl = c.control.iter().find(|x| x.id == j.id).unwrap();
            let unbuilt = ctl
                .needs
                .iter()
                .any(|f| matches!(f, Fact::HumanApprovalRecorded));
            assert_eq!(
                j.level == Level::NotShown,
                unbuilt || ctl.ceiling == Level::NotShown,
                "{}",
                j.id
            );
        }
        // With no verified changes, nothing that needs them may say more than not shown.
        for j in judge(&c, &Facts::default()) {
            let ctl = c.control.iter().find(|x| x.id == j.id).unwrap();
            if ctl.needs.contains(&Fact::EveryChangeVerified) {
                assert_eq!(j.level, Level::NotShown, "{}", j.id);
            }
        }
    }
}
