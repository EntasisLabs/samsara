//! Pure, run-local scheduling. The caller binds snapshots and attempt tokens to
//! one immutable plan and run. Atomically persist `Decision::next` and enqueue
//! `ready` against the input revision; discard decisions on a revision conflict.
//! A running reservation never expires here: recovery must explicitly report
//! failure after fencing a lost worker. No clocks, storage or worker management.

use crate::CiResult;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    #[serde(default)]
    pub needs: Vec<String>,
    /// Includes the first attempt.
    #[serde(default = "one")]
    pub max_attempts: u32,
}

fn one() -> u32 {
    1
}

impl Default for Job {
    fn default() -> Self {
        Self {
            id: String::new(),
            needs: Vec::new(),
            max_attempts: one(),
        }
    }
}

/// Predicate over direct dependencies. Run cancellation overrides every predicate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    #[default]
    Success,
    Failure,
    Always,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Wait,
    Skip,
    Open,
}

#[derive(Debug)]
pub struct Plan {
    conditions: BTreeMap<String, Condition>,
    jobs: BTreeMap<String, Job>,
    order: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: String,
    pub number: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Succeeded,
    /// Retry while budget remains.
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Running(u32),
    AwaitingReview(u32),
    Finished(u32, Outcome),
}

/// Latest attempt per started job. Absence means never started; dependency
/// skips are derived, not additional durable events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub jobs: BTreeMap<String, State>,
    pub cancelled: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Decision {
    pub next: Snapshot,
    pub ready: Vec<Attempt>,
    /// Jobs paused at a human/visual review gate awaiting approval or rejection.
    pub awaiting_review: Vec<Attempt>,
    /// Terminal dependency skips, including those from earlier evaluations.
    pub skipped: BTreeSet<String>,
    /// Running attempts requiring cancellation until acknowledged.
    pub cancel: Vec<Attempt>,
    /// No more launches or outstanding attempts (not necessarily successful).
    pub complete: bool,
}

impl Decision {
    /// Skips are neutral. A successful handler cannot erase an exhausted failure.
    pub fn outcome(&self) -> Option<Outcome> {
        if !self.complete {
            return None;
        }
        let has = |outcome| {
            self.next
                .jobs
                .values()
                .any(|state| matches!(state, State::Finished(_, value) if *value == outcome))
        };
        Some(if self.next.cancelled || has(Outcome::Cancelled) {
            Outcome::Cancelled
        } else if has(Outcome::Failed) {
            Outcome::Failed
        } else {
            Outcome::Succeeded
        })
    }
}

impl Plan {
    /// Kahn's algorithm with lexical tie-breaking, independent of input order.
    pub fn new(jobs: impl IntoIterator<Item = Job>) -> CiResult<Self> {
        Self::with_conditions(jobs, BTreeMap::new())
    }

    /// Explicit conditions require at least one dependency. Omitted means success.
    pub fn with_conditions(
        jobs: impl IntoIterator<Item = Job>,
        conditions: BTreeMap<String, Condition>,
    ) -> CiResult<Self> {
        let mut by_id = BTreeMap::new();
        for job in jobs {
            if job.id.trim().is_empty() || job.max_attempts == 0 {
                return Err(format!("invalid id or attempt budget: {:?}", job.id));
            }
            let id = job.id.clone();
            if by_id.insert(id.clone(), job).is_some() {
                return Err(format!("duplicate job {id}"));
            }
        }
        for id in conditions.keys() {
            let job = by_id
                .get(id)
                .ok_or_else(|| format!("condition for unknown job {id}"))?;
            if job.needs.is_empty() {
                return Err(format!("{id}: condition requires needs"));
            }
        }
        let mut remaining = BTreeMap::new();
        let mut children = BTreeMap::<&str, BTreeSet<&str>>::new();
        let mut roots = BTreeSet::new();
        for job in by_id.values() {
            let id = job.id.as_str();
            remaining.insert(id, job.needs.len());
            if job.needs.is_empty() {
                roots.insert(id);
            }
            for dep in &job.needs {
                if !by_id.contains_key(dep) {
                    return Err(format!("{id}: missing dependency {dep}"));
                }
                if !children.entry(dep).or_default().insert(id) {
                    return Err(format!("{id}: duplicate dependency {dep}"));
                }
            }
        }
        let mut order = Vec::new();
        while let Some(id) = roots.pop_first() {
            order.push(id.to_owned());
            if let Some(edges) = children.get(id) {
                for &child in edges {
                    let count = remaining.get_mut(child).expect("registered job");
                    *count -= 1;
                    if *count == 0 {
                        roots.insert(child);
                    }
                }
            }
        }
        if order.len() != by_id.len() {
            return Err("dependency cycle".into());
        }
        Ok(Self {
            jobs: by_id,
            order,
            conditions,
        })
    }

    pub fn conditions(&self) -> &BTreeMap<String, Condition> {
        &self.conditions
    }

    // Reconstruct skips in topological order, including on restart. A started
    // job must have passed the same gate that would authorize its launch.
    fn evaluate(&self, snapshot: &Snapshot) -> CiResult<BTreeMap<&str, Gate>> {
        for id in snapshot.jobs.keys() {
            if !self.jobs.contains_key(id) {
                return Err(format!("unknown job {id}"));
            }
        }
        let mut gates = BTreeMap::new();
        for id in &self.order {
            let job = &self.jobs[id];
            let mut pending = false;
            let mut failed = false;
            let mut blocked = false;
            for dep in &job.needs {
                match snapshot.jobs.get(dep) {
                    Some(State::Finished(_, Outcome::Succeeded)) => (),
                    Some(State::Finished(n, Outcome::Failed))
                        if *n == self.jobs[dep].max_attempts =>
                    {
                        failed = true
                    }
                    Some(State::Finished(_, Outcome::Cancelled)) => blocked = true,
                    None if gates[dep.as_str()] == Gate::Skip => blocked = true,
                    _ => pending = true,
                }
            }
            let gate = match self.conditions.get(id).copied().unwrap_or_default() {
                // Preserve early skip for a definitively impossible success.
                Condition::Success if blocked || failed => Gate::Skip,
                _ if pending => Gate::Wait,
                Condition::Failure if !failed => Gate::Skip,
                _ => Gate::Open,
            };
            if let Some(
                State::Running(n) | State::AwaitingReview(n) | State::Finished(n, _),
            ) = snapshot.jobs.get(id)
                && (!(1..=job.max_attempts).contains(n) || gate != Gate::Open)
            {
                return Err(format!("invalid attempt or unmet dependencies: {id} #{n}"));
            }
            gates.insert(id.as_str(), gate);
        }
        Ok(gates)
    }

    /// `limit` is total parallelism, not extra slots. Zero pauses launches.
    /// Set the durable cancellation flag monotonically to suppress all new
    /// work (including retries) and request cancellation of running attempts.
    pub fn decide(&self, snapshot: &Snapshot, limit: usize) -> CiResult<Decision> {
        self.decide_matching(snapshot, limit, |_| true)
    }

    /// Reserve a compatible slot before spending an attempt. The closure runs
    /// only for launchable jobs; keep reservations local to this decision.
    pub fn decide_matching(
        &self,
        snapshot: &Snapshot,
        limit: usize,
        mut reserve: impl FnMut(&str) -> bool,
    ) -> CiResult<Decision> {
        let gates = self.evaluate(snapshot)?;
        let running = snapshot
            .jobs
            .values()
            .filter(|s| matches!(s, State::Running(_)))
            .count();
        let slots = limit.saturating_sub(running);
        let mut decision = Decision {
            next: snapshot.clone(),
            ready: Vec::new(),
            awaiting_review: Vec::new(),
            skipped: BTreeSet::new(),
            cancel: Vec::new(),
            complete: running == 0,
        };
        for id in &self.order {
            let job = &self.jobs[id];
            let number = match snapshot.jobs.get(id).copied() {
                Some(State::Running(number)) => {
                    if snapshot.cancelled {
                        decision.cancel.push(Attempt {
                            id: id.clone(),
                            number,
                        });
                    }
                    continue;
                }
                Some(State::AwaitingReview(number)) => {
                    if snapshot.cancelled {
                        decision
                            .next
                            .jobs
                            .insert(id.clone(), State::Finished(number, Outcome::Cancelled));
                    } else {
                        decision.awaiting_review.push(Attempt {
                            id: id.clone(),
                            number,
                        });
                        decision.complete = false;
                    }
                    continue;
                }
                Some(State::Finished(_, Outcome::Succeeded)) => continue,
                Some(State::Finished(n, Outcome::Failed)) if n < job.max_attempts => n + 1,
                Some(State::Finished(..)) => continue,
                None => 1,
            };
            if gates[id.as_str()] == Gate::Skip {
                decision.skipped.insert(id.clone());
                continue;
            }
            if snapshot.cancelled {
                continue;
            }
            decision.complete = false;
            if decision.ready.len() < slots && gates[id.as_str()] == Gate::Open && reserve(id) {
                decision.ready.push(Attempt {
                    id: id.clone(),
                    number,
                });
                decision
                    .next
                    .jobs
                    .insert(id.clone(), State::Running(number));
            }
        }
        Ok(decision)
    }

    /// Transition a running attempt into a paused review gate without holding a worker slot.
    pub fn pause_for_review(&self, snapshot: &Snapshot, attempt: &Attempt) -> CiResult<Snapshot> {
        self.evaluate(snapshot)?;
        if snapshot.jobs.get(&attempt.id) != Some(&State::Running(attempt.number)) {
            return Err(format!("stale attempt {} #{}", attempt.id, attempt.number));
        }
        if snapshot.cancelled {
            return Err("run cancelled".into());
        }
        let mut next = snapshot.clone();
        next.jobs
            .insert(attempt.id.clone(), State::AwaitingReview(attempt.number));
        Ok(next)
    }

    /// Settle a paused review gate as approved (Succeeded) or rejected (Failed).
    pub fn settle_review(
        &self,
        snapshot: &Snapshot,
        attempt: &Attempt,
        approved: bool,
    ) -> CiResult<Snapshot> {
        self.evaluate(snapshot)?;
        if snapshot.jobs.get(&attempt.id) != Some(&State::AwaitingReview(attempt.number)) {
            return Err(format!(
                "job {} #{} is not awaiting review",
                attempt.id, attempt.number
            ));
        }
        if snapshot.cancelled {
            return Err("run cancelled".into());
        }
        let outcome = if approved {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        };
        let mut next = snapshot.clone();
        next.jobs
            .insert(attempt.id.clone(), State::Finished(attempt.number, outcome));
        Ok(next)
    }

    /// Only the current running attempt can finish. Once cancellation wins,
    /// only a cancellation acknowledgement can retire the reservation.
    pub fn finish(
        &self,
        snapshot: &Snapshot,
        attempt: &Attempt,
        outcome: Outcome,
    ) -> CiResult<Snapshot> {
        self.evaluate(snapshot)?;
        if snapshot.jobs.get(&attempt.id) != Some(&State::Running(attempt.number)) {
            return Err(format!("stale attempt {} #{}", attempt.id, attempt.number));
        }
        if snapshot.cancelled && outcome != Outcome::Cancelled {
            return Err("run cancelled".into());
        }
        let mut next = snapshot.clone();
        next.jobs
            .insert(attempt.id.clone(), State::Finished(attempt.number, outcome));
        Ok(next)
    }
}
