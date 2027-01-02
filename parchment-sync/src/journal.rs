//! A dot identifies a single device's durable edit, including a manual
//! resolution. Its context names exactly the changes that device had seen.
//! A relay forwards the original dots unchanged. Reading or automatically
//! merging two branches never creates a new edit to send back and forth.
use crate::merge::{self, Conflict, Side};
use anyhow::{Context, Result, bail, ensure};
use parchment_core::model::{Id, Workspace};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

mod patch;
use patch::Patch;
#[cfg(test)]
mod tests;

pub(crate) type Dot = (Id, u64);
pub(crate) type Vector = BTreeMap<Id, u64>;

#[derive(Serialize, Deserialize, PartialEq)]
struct Change {
    dot: Dot,
    context: Vector,
    /// Ordinary edits are relative to the exact state of all parents. A
    /// conflict has no such state, so a resolution uses one designated parent.
    resolution: bool,
    patch: Patch,
}

impl Change {
    fn clock(&self) -> Vector {
        let mut clock = self.context.clone();
        clock.insert(self.dot.0, self.dot.1);
        clock
    }
}

#[derive(Default)]
pub(crate) struct Journal {
    tip: Vector,
    changes: BTreeMap<Dot, Change>,
    // A multi-way review can take several rounds. Hold only the latest
    // approved prefix until there is a single valid resolution to publish.
    approved: Option<(Vector, Arc<Workspace>)>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Clean is the common result and moves straight to the editor"
)]
pub(crate) enum Materialized {
    Clean(Workspace),
    Conflict(Box<Review>),
}

fn dots(clock: &Vector) -> impl Iterator<Item = Dot> + '_ {
    clock.iter().map(|(&peer, &n)| (peer, n))
}

fn contains(clock: &Vector, (peer, n): Dot) -> bool {
    clock.get(&peer).is_some_and(|&seen| seen >= n)
}

fn intersection(a: &Vector, b: &Vector) -> Vector {
    dots(a)
        .filter_map(|(peer, n)| Some((peer, n.min(*b.get(&peer)?))))
        .collect()
}

fn extend(a: &mut Vector, b: &Vector) {
    for (peer, n) in dots(b) {
        let current = a.entry(peer).or_default();
        *current = (*current).max(n);
    }
}

// Called only for verified, contiguous histories. Its value cannot exceed
// the total number of entries. Ancestors always have smaller cardinality.
fn count(clock: &Vector) -> u64 {
    clock.values().sum()
}

impl Journal {
    #[cfg(test)]
    pub(crate) fn from_entries(entries: impl IntoIterator<Item = (Dot, Vec<u8>)>) -> Result<Self> {
        Self::from_fallible_entries(entries.into_iter().map(Ok))
    }

    // The transport can decrypt and decompress one change at a time.
    pub(crate) fn from_fallible_entries(
        entries: impl IntoIterator<Item = Result<(Dot, Vec<u8>)>>,
    ) -> Result<Self> {
        let mut journal = Self::default();
        for entry in entries {
            let (dot, bytes) = entry?;
            let change: Change = serde_json::from_slice(&bytes).context("Unreadable LAN change")?;
            ensure!(
                dot == change.dot && dot.1 > 0,
                "Invalid LAN change identity"
            );
            if let Some(old) = journal.changes.get(&dot) {
                ensure!(
                    *old == change,
                    "A device published two different edits with the same sequence number"
                );
                continue;
            }
            let n = journal.tip.entry(dot.0).or_default();
            *n = (*n).max(dot.1);
            journal.changes.insert(dot, change);
        }
        let mut roots = 0;
        for (&(peer, n), change) in &journal.changes {
            let parents = &change.context;
            ensure!(
                parents.get(&peer).copied().unwrap_or(0) == n - 1,
                "Non-linear LAN change sequence"
            );
            roots += usize::from(parents.is_empty());
            // Every prerequisite must itself be fully included. Together
            // with linear per-author sequences, this also excludes cycles.
            for parent in dots(parents) {
                let prior = journal
                    .changes
                    .get(&parent)
                    .context("Missing earlier LAN change")?;
                ensure!(
                    dots(&prior.context).all(|p| contains(parents, p)),
                    "Incomplete LAN change history"
                );
            }
        }
        ensure!(
            journal.changes.is_empty() || roots == 1,
            "Unrelated LAN histories"
        );
        Ok(journal)
    }

    pub(crate) fn vector(&self) -> Vector {
        self.tip.clone()
    }

    pub(crate) fn entries_since(&self, known: &Vector) -> Result<Vec<(Dot, Vec<u8>)>> {
        self.changes
            .iter()
            .filter(|(dot, _)| !contains(known, **dot))
            .map(|(&dot, change)| Ok((dot, serde_json::to_vec(change)?)))
            .collect()
    }

    fn append(&mut self, device: Id, base: &Workspace, current: &Workspace, resolution: bool) {
        let dot = (
            device,
            self.tip.get(&device).copied().unwrap_or_default() + 1,
        );
        let change = Change {
            dot,
            context: self.vector(),
            resolution,
            patch: Patch::between(base, current),
        };
        self.changes.insert(dot, change);
        self.tip.insert(device, dot.1);
        self.approved = None;
    }

    /// Build a signed change's plaintext from the *already materialized*
    /// applied frontier, without opening unrelated historical patches.
    pub(crate) fn next_entry(
        device: Id,
        context: &Vector,
        base: &Workspace,
        checked: &parchment_core::storage::ValidatedWorkspace,
    ) -> Result<(Dot, Vec<u8>)> {
        let current = checked.snapshot();
        let mut journal = Self {
            tip: context.clone(),
            ..Default::default()
        };
        journal.append(device, base, current, false);
        let (dot, change) = journal.changes.pop_first().unwrap();
        Ok((dot, serde_json::to_vec(&change)?))
    }

    /// A peer's linear extension of our applied frontier needs no DAG
    /// replay. Branches and resolutions use the regular merge planner.
    pub(crate) fn apply_next(
        doc: &mut Workspace,
        frontier: &mut Vector,
        dot: Dot,
        bytes: &[u8],
    ) -> Result<bool> {
        let change: Change = serde_json::from_slice(bytes).context("Unreadable LAN change")?;
        ensure!(
            dot == change.dot && dot.1 > 0,
            "Invalid LAN change identity"
        );
        if change.resolution || &change.context != frontier {
            return Ok(false);
        }
        ensure!(
            frontier.get(&dot.0).copied().unwrap_or_default() == dot.1 - 1,
            "Non-linear LAN change sequence"
        );
        change.patch.apply(doc)?;
        frontier.insert(dot.0, dot.1);
        Ok(true)
    }

    pub(crate) fn capture(&mut self, device: Id, current: &Workspace) -> Result<()> {
        current.validate()?;
        ensure!(
            self.approved.is_none(),
            "Finish reviewing LAN changes before editing"
        );
        let Materialized::Clean(previous) = self.materialize()? else {
            bail!("Review conflicting changes before editing");
        };
        if self.tip.is_empty() || &previous != current {
            self.append(device, &previous, current, false);
        }
        Ok(())
    }

    fn anchor(&self, clock: &Vector) -> Option<Dot> {
        dots(clock).max_by_key(|p| (count(&self.changes[p].context), *p))
    }

    fn single(&self, clock: &Vector) -> Option<Dot> {
        self.anchor(clock)
            .filter(|key| count(&self.changes[key].context) + 1 == count(clock))
    }

    /// Exclude any tip already contained in another branch. Merge the
    /// remaining tips in dot order, independent of origin or arrival order.
    fn heads(&self, clock: &Vector) -> Vec<Dot> {
        let mut covered = Vector::new();
        for dot in dots(clock) {
            extend(&mut covered, &self.changes[&dot].context);
        }
        dots(clock).filter(|d| !contains(&covered, *d)).collect()
    }

    // Resolutions supersede all parents, including the rejected versions.
    // Choose the parent with most history and use its dot as a stable tie
    // break. All replicas reconstruct the exact same patch base.
    fn resolution_base(&self, context: &Vector) -> Result<Vector> {
        let dot = self
            .anchor(context)
            .context("Missing conflicting revision")?;
        ensure!(self.single(context).is_none(), "Invalid LAN resolution");
        Ok(self.changes[&dot].clock())
    }

    fn step(&self, clock: &Vector, show: bool) -> Result<Step> {
        if clock.is_empty() {
            return Ok(Step::Empty);
        }
        if show
            && let Some((prefix, doc)) = &self.approved
            && prefix == clock
        {
            return Ok(Step::Approved(doc.clone()));
        }
        if let Some(dot) = self.single(clock) {
            let change = &self.changes[&dot];
            let base = if change.resolution {
                self.resolution_base(&change.context)?
            } else {
                change.context.clone()
            };
            return Ok(Step::Apply { dot, base });
        }
        let mut heads = self.heads(clock);
        let last = heads.pop().context("Missing LAN head")?;
        let right = self.changes[&last].clock();
        let mut left = Vector::new();
        for dot in heads {
            extend(&mut left, &self.changes[&dot].clock());
        }
        let shared = intersection(&left, &right);
        ensure!(!shared.is_empty(), "Unrelated LAN branches");
        Ok(Step::Merge {
            left,
            right,
            shared,
        })
    }

    pub(crate) fn materialize(&self) -> Result<Materialized> {
        self.project(&self.tip)
    }

    // A patch can depend on the automatic merge of many concurrent changes.
    // Plan dependencies iteratively, then evaluate each frontier once in
    // increasing causal order. A linear history reuses one workspace buffer.
    fn project(&self, tip: &Vector) -> Result<Materialized> {
        let mut pending = vec![(tip.clone(), true)];
        let mut order = BTreeMap::new();
        let mut bases = BTreeMap::<Vector, Base>::new();
        while let Some((clock, show)) = pending.pop() {
            let slot = bases.entry(clock.clone()).or_default();
            slot.uses += 1;
            if slot.uses > 1 {
                continue;
            }
            let step = self.step(&clock, show)?;
            match &step {
                Step::Apply { base, .. } => pending.push((base.clone(), false)),
                Step::Merge {
                    left,
                    right,
                    shared,
                } => {
                    // Only the ordered prefixes of the current heads should
                    // prompt the user. A conflicting *common ancestor* means
                    // the devices independently resolved an earlier conflict.
                    pending.push((left.clone(), show));
                    pending.push((right.clone(), false));
                    pending.push((shared.clone(), false));
                }
                _ => {}
            }
            order.insert((count(&clock), clock), (show, step));
        }
        for ((_, clock), (show, step)) in order {
            let workspace = match step {
                Step::Empty => Some(Workspace::default()),
                Step::Approved(workspace) => Some((*workspace).clone()),
                Step::Apply { dot, base } => {
                    let mut workspace = take(&mut bases, &base)?
                        .context("LAN change depends on unresolved edits")?;
                    self.changes[&dot].patch.apply(&mut workspace)?;
                    Some(workspace)
                }
                Step::Merge {
                    left,
                    right,
                    shared,
                } => {
                    let left = take(&mut bases, &left)?;
                    let right = take(&mut bases, &right)?.context("Missing LAN branch")?;
                    let base = take(&mut bases, &shared)?;
                    let Some(left) = left else { continue };
                    if left == right {
                        Some(left)
                    } else if let Some(base) = base {
                        let plan = merge::merge(&base, &left, &right, &[])?;
                        if plan.conflicts.is_empty() {
                            Some(plan.workspace)
                        } else if show {
                            return Ok(Materialized::Conflict(Box::new(Review::new(
                                tip.clone(),
                                clock,
                                left,
                                right,
                                base,
                                plan,
                            ))));
                        } else {
                            None
                        }
                    } else if show {
                        left.validate()?;
                        right.validate()?;
                        return Ok(Materialized::Conflict(Box::new(Review::competing(
                            tip.clone(),
                            clock,
                            left,
                            right,
                        ))));
                    } else {
                        None
                    }
                }
            };
            bases
                .get_mut(&clock)
                .context("Missing LAN revision")?
                .workspace = workspace;
        }
        let doc = take(&mut bases, tip)?.context("Unresolved LAN revision")?;
        doc.validate()?;
        Ok(Materialized::Clean(doc))
    }

    fn append_resolution(&mut self, device: Id, doc: &Workspace) -> Result<()> {
        let base = self.resolution_base(&self.tip)?;
        let Materialized::Clean(parent) = self.project(&base)? else {
            bail!("Invalid LAN parent")
        };
        self.append(device, &parent, doc, true);
        Ok(())
    }

    pub(crate) fn resolve(&mut self, device: Id, review: &mut Review) -> Result<()> {
        let Materialized::Conflict(current) = self.materialize()? else {
            bail!("These LAN changes have already been resolved");
        };
        ensure!(
            current.tip == review.tip
                && current.scope == review.scope
                && current.left == review.left
                && current.right == review.right
                && current.base == review.base,
            "Review the latest LAN changes before resolving"
        );
        let resolved = review.resolve()?;
        if review.scope == self.tip {
            return self.append_resolution(device, &resolved);
        }
        let previous = self
            .approved
            .replace((review.scope.clone(), Arc::new(resolved)));
        // An independent remaining branch may merge without any more prompts.
        let result = self.materialize().and_then(|next| match next {
            Materialized::Conflict(_) => Ok(()),
            Materialized::Clean(doc) => self.append_resolution(device, &doc),
        });
        if result.is_err() {
            self.approved = previous;
        }
        result
    }
}

enum Step {
    Empty,
    Approved(Arc<Workspace>),
    Apply {
        dot: Dot,
        base: Vector,
    },
    Merge {
        left: Vector,
        right: Vector,
        shared: Vector,
    },
}

fn take(bases: &mut BTreeMap<Vector, Base>, clock: &Vector) -> Result<Option<Workspace>> {
    let cached = bases
        .get_mut(clock)
        .context("Missing shared LAN revision")?;
    cached.uses = cached
        .uses
        .checked_sub(1)
        .context("Unexpected LAN dependency")?;
    if cached.uses == 0 {
        Ok(cached.workspace.take())
    } else {
        Ok(cached.workspace.clone())
    }
}

#[derive(Default)]
struct Base {
    uses: usize,
    workspace: Option<Workspace>,
}

pub struct Review {
    /// For the editor's stale-local-edit guard. The branch order used in
    /// the preview and the choices is independent of this field.
    pub before: Arc<Workspace>,
    pub conflicts: Vec<Conflict>,
    pub choices: Vec<Option<Side>>,
    pub whole: bool,
    pub(crate) pending: Option<Box<crate::PendingMerge>>,
    tip: Vector,
    scope: Vector,
    left: Arc<Workspace>,
    right: Workspace,
    base: Option<Workspace>,
}

impl Review {
    fn new(
        tip: Vector,
        scope: Vector,
        left: Workspace,
        right: Workspace,
        base: Workspace,
        plan: merge::Plan,
    ) -> Self {
        let left = Arc::new(left);
        Self {
            before: left.clone(),
            choices: vec![None; plan.conflicts.len()],
            conflicts: plan.conflicts,
            whole: plan.whole,
            pending: None,
            tip,
            scope,
            left,
            right,
            base: Some(base),
        }
    }

    fn competing(tip: Vector, scope: Vector, left: Workspace, right: Workspace) -> Self {
        let summary = |w: &Workspace| {
            format!(
                "{} pages · {} databases",
                w.pages.len(),
                w.collections.len()
            )
        };
        let conflicts = vec![Conflict {
            label: "Independent resolutions disagree. Choose one complete workspace.".into(),
            local: summary(&left),
            remote: summary(&right),
        }];
        let left = Arc::new(left);
        Self {
            before: left.clone(),
            choices: vec![None],
            conflicts,
            whole: true,
            pending: None,
            tip,
            scope,
            left,
            right,
            base: None,
        }
    }

    pub fn resolve(&mut self) -> Result<Workspace> {
        ensure!(
            !self.choices.is_empty()
                && self.choices.len() == self.conflicts.len()
                && self.choices.iter().all(Option::is_some),
            "Choose a version for every conflict"
        );
        if self.whole {
            ensure!(self.choices.len() == 1, "Choose a complete workspace");
            return Ok(match self.choices[0].unwrap() {
                Side::Local => (*self.left).clone(),
                Side::Remote => self.right.clone(),
            });
        }
        let plan = merge::merge(
            self.base.as_ref().context("Missing common revision")?,
            &self.left,
            &self.right,
            &self.choices,
        )?;
        if plan.whole {
            self.whole = true;
            self.conflicts = plan.conflicts;
            self.choices = vec![None];
            bail!("Those choices cannot be combined. Choose a complete workspace or cancel.");
        }
        ensure!(
            plan.conflicts == self.conflicts,
            "Changes need to be reviewed again"
        );
        Ok(plan.workspace)
    }
}
