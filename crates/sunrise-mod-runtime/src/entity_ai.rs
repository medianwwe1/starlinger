//! Validated custom living-entity definitions and deterministic goal evaluation.
//!
//! This is the first Rust-side execution layer for Java-defined mobs. It deliberately emits
//! engine-neutral actions; the game adapter must apply those actions to live entity instances.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CustomEntityDefinition {
    pub id: String,
    #[serde(default = "default_width")]
    pub width: f32,
    #[serde(default = "default_height")]
    pub height: f32,
    #[serde(default = "default_health")]
    pub max_health: f32,
    #[serde(default = "default_speed")]
    pub movement_speed: f32,
    #[serde(default)]
    pub attack_damage: f32,
    #[serde(default)]
    pub goals: Vec<AiGoal>,
}

fn default_width() -> f32 { 0.6 }
fn default_height() -> f32 { 1.8 }
fn default_health() -> f32 { 20.0 }
fn default_speed() -> f32 { 0.1 }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct AiGoal {
    pub priority: u8,
    pub kind: AiGoalKind,
    #[serde(default = "default_range")]
    pub range: f32,
    #[serde(default = "default_multiplier")]
    pub speed_multiplier: f32,
    #[serde(default = "default_health_ratio")]
    pub health_ratio: f32,
}

fn default_range() -> f32 { 16.0 }
fn default_multiplier() -> f32 { 1.0 }
fn default_health_ratio() -> f32 { 0.5 }

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiGoalKind {
    MeleeAttack,
    FleeLowHealth,
    LookAtNearest,
    Wander,
    FollowOwner,
    Swim,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AiAction {
    AttackTarget { damage: f32 },
    MoveTowardTarget { speed: f32 },
    MoveAwayFromTarget { speed: f32 },
    LookAtTarget,
    Wander { speed: f32 },
    FollowOwner { speed: f32 },
    SwimUp,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AiContext {
    pub health: f32,
    pub max_health: f32,
    pub target_distance: Option<f32>,
    pub owner_distance: Option<f32>,
    pub in_water: bool,
    pub has_ground: bool,
}

impl CustomEntityDefinition {
    pub fn validate(&self, expected_namespace: &str) -> Result<(), String> {
        let id = sunrise_core::identifier::Identifier::parse_namespaced(&self.id)
            .ok_or_else(|| format!("invalid custom entity identifier: {}", self.id))?;
        if id.namespace() != expected_namespace {
            return Err(format!("custom entity {} is outside mod namespace {}", self.id, expected_namespace));
        }
        finite_range("width", self.width, 0.05, 32.0)?;
        finite_range("height", self.height, 0.05, 64.0)?;
        finite_range("max_health", self.max_health, 0.01, 1_000_000.0)?;
        finite_range("movement_speed", self.movement_speed, 0.0, 1024.0)?;
        finite_range("attack_damage", self.attack_damage, 0.0, 1_000_000.0)?;
        let mut priorities = BTreeSet::new();
        for goal in &self.goals {
            if !priorities.insert(goal.priority) {
                return Err(format!("duplicate AI goal priority {}", goal.priority));
            }
            finite_range("goal range", goal.range, 0.0, 1024.0)?;
            finite_range("goal speed multiplier", goal.speed_multiplier, 0.0, 64.0)?;
            finite_range("goal health ratio", goal.health_ratio, 0.0, 1.0)?;
        }
        Ok(())
    }

    /// Evaluate goals in ascending priority order. One action is selected per game tick.
    pub fn tick_ai(&self, context: AiContext) -> AiAction {
        if !context.health.is_finite() || !context.max_health.is_finite()
            || context.max_health <= 0.0 || context.health <= 0.0 {
            return AiAction::Idle;
        }
        let mut goals = self.goals.iter().collect::<Vec<_>>();
        goals.sort_by_key(|goal| goal.priority);
        for goal in goals {
            let target_distance = context.target_distance.filter(|d| d.is_finite() && *d >= 0.0);
            let owner_distance = context.owner_distance.filter(|d| d.is_finite() && *d >= 0.0);
            let speed = self.movement_speed * goal.speed_multiplier;
            let action = match goal.kind {
                AiGoalKind::Swim if context.in_water => Some(AiAction::SwimUp),
                AiGoalKind::FleeLowHealth
                    if context.health / context.max_health <= goal.health_ratio
                        && target_distance.is_some_and(|d| d <= goal.range) =>
                    Some(AiAction::MoveAwayFromTarget { speed }),
                AiGoalKind::MeleeAttack if target_distance.is_some_and(|d| d <= goal.range) => {
                    if target_distance.is_some_and(|d| d <= 2.0) {
                        Some(AiAction::AttackTarget { damage: self.attack_damage })
                    } else {
                        Some(AiAction::MoveTowardTarget { speed })
                    }
                }
                AiGoalKind::LookAtNearest if target_distance.is_some_and(|d| d <= goal.range) =>
                    Some(AiAction::LookAtTarget),
                AiGoalKind::FollowOwner if owner_distance.is_some_and(|d| d > 2.0 && d <= goal.range) =>
                    Some(AiAction::FollowOwner { speed }),
                AiGoalKind::Wander if context.has_ground =>
                    Some(AiAction::Wander { speed }),
                _ => None,
            };
            if let Some(action) = action { return action; }
        }
        AiAction::Idle
    }
}

fn finite_range(name: &str, value: f32, min: f32, max: f32) -> Result<(), String> {
    if !value.is_finite() || value < min || value > max {
        Err(format!("{name} must be finite and between {min} and {max}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mob() -> CustomEntityDefinition {
        CustomEntityDefinition {
            id: "example:brute".into(), width: 0.9, height: 2.2, max_health: 40.0,
            movement_speed: 0.25, attack_damage: 6.0,
            goals: vec![
                AiGoal { priority: 0, kind: AiGoalKind::MeleeAttack, range: 16.0, speed_multiplier: 1.2, health_ratio: 0.5 },
                AiGoal { priority: 1, kind: AiGoalKind::Wander, range: 16.0, speed_multiplier: 0.8, health_ratio: 0.5 },
            ],
        }
    }

    #[test]
    fn validates_custom_entity_and_goal_configuration() {
        assert!(mob().validate("example").is_ok());
        let mut invalid = mob();
        invalid.width = f32::NAN;
        assert!(invalid.validate("example").is_err());
        let mut foreign = mob();
        foreign.id = "minecraft:zombie".into();
        assert!(foreign.validate("example").is_err());
    }

    #[test]
    fn rejects_duplicate_priorities_and_unbounded_goals() {
        let mut invalid = mob();
        invalid.goals.push(invalid.goals[0].clone());
        assert!(invalid.validate("example").unwrap_err().contains("duplicate"));
        let mut invalid = mob();
        invalid.goals[0].range = f32::INFINITY;
        assert!(invalid.validate("example").is_err());
    }

    #[test]
    fn melee_goal_moves_then_attacks() {
        let mob = mob();
        assert_eq!(mob.tick_ai(AiContext { health: 40.0, max_health: 40.0, target_distance: Some(5.0), owner_distance: None, in_water: false, has_ground: true }), AiAction::MoveTowardTarget { speed: 0.3 });
        assert_eq!(mob.tick_ai(AiContext { health: 40.0, max_health: 40.0, target_distance: Some(1.5), owner_distance: None, in_water: false, has_ground: true }), AiAction::AttackTarget { damage: 6.0 });
    }

    #[test]
    fn low_health_fleeing_preempts_later_goals() {
        let mut mob = mob();
        mob.goals.insert(0, AiGoal { priority: 0, kind: AiGoalKind::FleeLowHealth, range: 10.0, speed_multiplier: 1.5, health_ratio: 0.5 });
        mob.goals[1].priority = 1;
        mob.goals[2].priority = 2;
        assert_eq!(mob.tick_ai(AiContext { health: 5.0, max_health: 40.0, target_distance: Some(4.0), owner_distance: None, in_water: false, has_ground: true }), AiAction::MoveAwayFromTarget { speed: 0.375 });
    }

    #[test]
    fn invalid_or_dead_context_safely_idles() {
        let mob = mob();
        assert_eq!(mob.tick_ai(AiContext { health: 0.0, max_health: 40.0, target_distance: Some(1.0), owner_distance: None, in_water: false, has_ground: true }), AiAction::Idle);
    }
}
