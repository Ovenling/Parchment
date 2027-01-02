//! Three-way workspace merge. Use stable IDs instead of vector positions or
//! display names. Binary data stays in the model's shared attachment buffers.
use anyhow::Result;
use parchment_core::{
    automations::{Rule, Run},
    database::{Collection, Value, View},
    model::{Block, BlockKind, Id, Library, MindMap, Page, Workspace},
    widgets::Widget,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub label: String,
    pub local: String,
    pub remote: String,
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub workspace: Workspace,
    pub conflicts: Vec<Conflict>,
    /// A structural conflict requires a fresh explicit choice of one whole
    /// input. Never reuse a per-item decision as a workspace-wide decision.
    pub whole: bool,
}

#[derive(Clone, Copy)]
struct Three<T> {
    base: T,
    local: T,
    remote: T,
}

impl<T> Three<T> {
    fn map<U>(self, f: impl Fn(T) -> U) -> Three<U> {
        Three {
            base: f(self.base),
            local: f(self.local),
            remote: f(self.remote),
        }
    }

    fn take(self, side: Side) -> T {
        match side {
            Side::Local => self.local,
            Side::Remote => self.remote,
        }
    }
}

impl<T: PartialEq> Three<T> {
    fn automatic(&self) -> Option<Side> {
        if self.local == self.remote || self.remote == self.base {
            Some(Side::Local)
        } else if self.local == self.base {
            Some(Side::Remote)
        } else {
            None
        }
    }
}

impl<T> Three<Option<T>> {
    fn present(self) -> Option<Three<T>> {
        Some(Three {
            base: self.base?,
            local: self.local?,
            remote: self.remote?,
        })
    }
}

fn keys<'a, K: Ord + Copy + 'a, T: 'a>(
    maps: Three<impl IntoIterator<Item = (&'a K, &'a T)>>,
) -> BTreeSet<K> {
    maps.base
        .into_iter()
        .chain(maps.local)
        .chain(maps.remote)
        .map(|(&key, _)| key)
        .collect()
}

fn brief(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .by_ref()
        .take(100)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

// If the change is far into a paragraph, two previews of just the beginning
// would hide the very edit the reader must choose between.
fn excerpts(a: &str, b: &str) -> (String, String) {
    let shared = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    if shared < 80 || a == b {
        return (brief(a), brief(b));
    }
    let excerpt = |s: &str| {
        let tail: String = s.chars().skip(shared - 32).take(101).collect();
        format!("…{}", brief(&tail))
    };
    (excerpt(a), excerpt(b))
}

fn page_summary(p: &Page) -> String {
    format!(
        "{} · {}{} blocks{}",
        brief(p.display_title()),
        p.mind_map
            .as_ref()
            .map_or_else(String::new, |map| format!("{} nodes · ", map.nodes.len())),
        p.blocks.len(),
        if p.trashed { " · In Trash" } else { "" }
    )
}

// A branch deletion removes its assignments as well as its blocks. Resolving
// those separately can keep an edited block but silently move it to the root.
fn deleted_branch_changed(pages: Three<&Page>, maps: Three<&MindMap>) -> bool {
    let nodes = maps.map(|map| {
        map.nodes
            .iter()
            .map(|n| (n.id, n))
            .collect::<BTreeMap<_, _>>()
    });
    let removed: BTreeSet<_> = nodes
        .base
        .keys()
        .copied()
        .filter(|id| nodes.local.contains_key(id) != nodes.remote.contains_key(id))
        .collect();
    if removed.is_empty() {
        return false;
    }
    fn contents<'a>(
        page: &'a Page,
        map: &MindMap,
        removed: &BTreeSet<Id>,
    ) -> BTreeMap<Id, Vec<&'a Block>> {
        let mut groups = BTreeMap::<Id, Vec<_>>::new();
        for block in &page.blocks {
            let node = map.owner(block.id);
            if removed.contains(&node) {
                groups.entry(node).or_default().push(block);
            }
        }
        groups
    }
    let original = contents(pages.base, maps.base, &removed);
    for side in [Side::Local, Side::Remote] {
        let map = maps.take(side);
        let now = contents(pages.take(side), map, &removed);
        if map.nodes.iter().any(|n| {
            removed.contains(&n.id)
                && (nodes.base[&n.id] != n || now.get(&n.id) != original.get(&n.id))
                || n.parent.is_some_and(|id| removed.contains(&id))
                    && nodes.base.get(&n.id).and_then(|old| old.parent) != n.parent
        }) {
            return true;
        }
    }
    false
}

fn block_summary(b: &Block) -> String {
    let mut out = if let Some(widget) = b.widget.as_ref() {
        format!(
            "{} · {}",
            widget.kind().label(),
            brief(&widget.search_text())
        )
    } else {
        b.text.plain()
    };
    if let BlockKind::Checklist { checked } = b.kind {
        let state = if checked { "Completed" } else { "Open" };
        out = format!("{state} · {out}");
    }
    if let Some(schedule) = b.reminder {
        out.push_str(&format!(" · {}", schedule.label()));
    }
    for file in [&b.attachment, &b.secondary].into_iter().flatten() {
        out.push_str(&format!(
            " {} ({} bytes)",
            brief(&file.name),
            file.bytes.len()
        ));
    }
    if out.trim().is_empty() {
        format!("{:?}", b.kind)
    } else {
        out
    }
}

// The page ID alone cannot distinguish competing selections from one page.
// Read only the selected blocks in the corresponding peer's version.
fn block_version(w: &Workspace, block: &Block) -> String {
    let BlockKind::PageEmbed { page } = block.kind else {
        return block_summary(block);
    };
    let Some(page) = page
        .filter(|&id| !w.is_hidden(id))
        .and_then(|id| w.pages.get(&id))
    else {
        return "Page unavailable".into();
    };
    let mut out = brief(page.display_title());
    if block.embedded_blocks.is_empty() {
        return format!("{out} · Whole page");
    }
    let mut selected: BTreeSet<_> = block.embedded_blocks.iter().copied().collect();
    let mut number = 0;
    page.visit_blocks(&mut |source| {
        number += 1;
        if selected.remove(&source.id) {
            out.push_str(&format!(" · Block {number}"));
            let text = brief(&source.text.plain());
            if !text.is_empty() {
                out.push(' ');
                out.push_str(&text);
            }
        }
    });
    if !selected.is_empty() {
        out.push_str(" · Missing blocks");
    }
    out
}

struct Merge<'a> {
    sources: Three<&'a Workspace>,
    choices: &'a [Option<Side>],
    conflicts: Vec<Conflict>,
    removed_records: BTreeMap<Id, Side>,
    incompatible: bool,
}

impl Merge<'_> {
    // A record's page and its cells live in different maps. Resolve a
    // delete-vs-edit exactly once and apply that decision to both halves.
    fn record_deletions(&mut self, input: Three<&Workspace>) {
        for (id, base) in &input.base.collections {
            let Some(sources) = input.map(|w| w.collections.get(id)).present() else {
                continue;
            };
            for (&row, old) in &base.records {
                let removed = |w: &Workspace, db: &Collection| {
                    !w.pages.contains_key(&row) && !db.records.contains_key(&row)
                };
                let modified = |w: &Workspace, db: &Collection| {
                    db.records.get(&row).is_some_and(|cells| {
                        cells != old
                            || w.pages[&row] != input.base.pages[&row]
                            || db.tracking.parents.get(&row) != base.tracking.parents.get(&row)
                    })
                };
                let (local, remote) = if removed(input.local, sources.local)
                    && modified(input.remote, sources.remote)
                {
                    ("Deleted".into(), page_summary(&input.remote.pages[&row]))
                } else if removed(input.remote, sources.remote)
                    && modified(input.local, sources.local)
                {
                    (page_summary(&input.local.pages[&row]), "Deleted".into())
                } else {
                    continue;
                };
                let label = format!("{} · {}", base.name, input.base.item_name(row));
                let side = self.conflict(&label, local, remote);
                self.removed_records.insert(row, side);
            }
        }
    }

    fn conflict(&mut self, label: &str, local: String, remote: String) -> Side {
        let index = self.conflicts.len();
        let (local, remote) = excerpts(&local, &remote);
        self.conflicts.push(Conflict {
            label: brief(label),
            local,
            remote,
        });
        self.choices
            .get(index)
            .copied()
            .flatten()
            .unwrap_or(Side::Local)
    }

    fn choose<T: PartialEq>(
        &mut self,
        v: Three<T>,
        label: &str,
        summary: impl Fn(&T) -> String,
    ) -> T {
        let side = v
            .automatic()
            .unwrap_or_else(|| self.conflict(label, summary(&v.local), summary(&v.remote)));
        v.take(side)
    }

    // Deletion vs edit and independent creations with the same ID are
    // conflicts, even when one side has no value left to render.
    fn item<T: PartialEq + Clone>(
        &mut self,
        v: Three<Option<&T>>,
        label: &str,
        summary: impl Fn(&T) -> String,
        combine: impl FnOnce(&mut Self, Three<&T>) -> T,
    ) -> Option<T> {
        if let Some(side) = v.automatic() {
            return v.take(side).cloned();
        }
        if let Some(all) = v.present() {
            return Some(combine(self, all));
        }
        self.choose(v, label, |item| {
            item.map_or_else(|| "Deleted".into(), &summary)
        })
        .cloned()
    }

    fn map_value<T: PartialEq + Clone>(
        &mut self,
        item: Three<Option<&T>>,
        label: impl FnOnce() -> String,
        summary: impl Fn(&T) -> String,
    ) -> Option<T> {
        let side = item.automatic().unwrap_or_else(|| {
            let describe = |value: Option<&T>| value.map_or_else(|| "Deleted".into(), &summary);
            self.conflict(&label(), describe(item.local), describe(item.remote))
        });
        item.take(side).cloned()
    }

    fn map<K: Copy + Ord, T: PartialEq + Clone>(
        &mut self,
        v: Three<&BTreeMap<K, T>>,
        label: impl Fn(K) -> String,
        summary: impl Fn(&T) -> String,
    ) -> BTreeMap<K, T> {
        keys(v)
            .into_iter()
            .filter_map(|id| {
                let value = self.map_value(v.map(|m| m.get(&id)), || label(id), &summary)?;
                Some((id, value))
            })
            .collect()
    }

    fn page(&mut self, v: Three<&Page>) -> Page {
        let name = brief(v.base.display_title());
        if v.local.trashed != v.remote.trashed {
            return self
                .choose(v, &format!("{name} · Trash"), |p| page_summary(p))
                .clone();
        }
        let mut page = v.local.clone();
        page.title = self
            .choose(v.map(|p| &p.title), &format!("{name} · Title"), |s| {
                brief(s)
            })
            .clone();
        (page.parent, page.position) = self.choose(
            v.map(|p| (p.parent, p.position)),
            &format!("{name} · Location"),
            |(parent, pos)| {
                format!(
                    "{} · Position {pos}",
                    parent.map_or_else(|| "Top level".into(), |id| id.to_string())
                )
            },
        );
        page.cover = self
            .choose(v.map(|p| &p.cover), &format!("{name} · Cover"), |c| {
                c.as_ref().map_or_else(
                    || "No cover".into(),
                    |bytes| format!("{} bytes", bytes.len()),
                )
            })
            .clone();
        page.icon = self
            .choose(v.map(|p| &p.icon), &format!("{name} · Icon"), |i| {
                i.as_deref().map_or_else(|| "No icon".into(), brief)
            })
            .clone();
        page.wide = self.choose(v.map(|p| p.wide), &name, ToString::to_string);
        page.locked = self.choose(v.map(|p| p.locked), &name, ToString::to_string);
        let maps = v.map(|p| p.mind_map.as_ref());
        if let Some(all) = maps.present()
            && (all.local != all.base || all.remote != all.base)
            && deleted_branch_changed(v, all)
        {
            let side = self.conflict(
                &format!("{name} · Mind map deletion versus edit"),
                page_summary(v.local),
                page_summary(v.remote),
            );
            let chosen = v.take(side);
            page.mind_map = chosen.mind_map.clone();
            page.blocks.clone_from(&chosen.blocks);
            return page;
        }
        page.mind_map = if let Some(side) = maps.automatic() {
            maps.take(side).cloned()
        } else if let Some(all) = maps.present()
            && all.base.root == all.local.root
            && all.base.root == all.remote.root
        {
            Some(MindMap {
                root: all.base.root,
                nodes: self.sequence(
                    all.map(|map| map.nodes.as_slice()),
                    |node| node.id,
                    &format!("{name} · Mind map"),
                    |node| {
                        format!(
                            "Offset ({}, {}) · Size {} · Node {} · Parent {}",
                            node.x,
                            node.y,
                            node.size
                                .map_or_else(|| "Automatic".into(), |[w, h]| format!("{w} × {h}")),
                            &node.id.simple().to_string()[..8],
                            node.parent.map_or_else(
                                || "None".into(),
                                |id| id.simple().to_string()[..8].to_owned()
                            ),
                        )
                    },
                    None,
                ),
                owners: self.map(
                    all.map(|map| &map.owners),
                    |_| format!("{name} · Block location"),
                    |node| format!("Node {node}"),
                ),
            })
        } else {
            return self
                .choose(v, &format!("{name} · Page type"), |p| page_summary(p))
                .clone();
        };
        page.blocks = self.sequence(
            v.map(|p| p.blocks.as_slice()),
            |b| b.id,
            &format!("{name} · Blocks"),
            block_summary,
            Some(Self::block),
        );
        page.prune_map_owners();
        if page.blocks.is_empty() && !v.local.blocks.is_empty() && !v.remote.blocks.is_empty() {
            self.incompatible = true;
        }
        page
    }

    fn block(&mut self, v: Three<&Block>, label: &str) -> Block {
        if matches!(v.base.kind, BlockKind::File | BlockKind::Image { .. })
            && v.base.kind == v.local.kind
            && v.base.kind == v.remote.kind
        {
            // A file replacement and a caption edit are independent.
            let shell = v.map(|b| {
                let mut b = b.clone();
                b.attachment = None;
                b
            });
            let files = v.map(|b| &b.attachment);
            if let (Some(side), Some(file)) = (shell.automatic(), files.automatic()) {
                let mut merged = shell.take(side);
                merged.attachment = files.take(file).clone();
                return merged;
            }
        }
        // Panels are page editors too. When the panel identities agree,
        // merge their bodies independently of layout presentation.
        let panels = v.map(|b| b.widget.as_deref().map_or(&[][..], Widget::panels));
        if !panels.base.is_empty()
            && panels
                .base
                .iter()
                .map(|p| p.id)
                .eq(panels.local.iter().map(|p| p.id))
            && panels
                .base
                .iter()
                .map(|p| p.id)
                .eq(panels.remote.iter().map(|p| p.id))
        {
            let shell = v.map(|b| {
                let mut b = b.clone();
                if let Some(Widget::Tabs(s) | Widget::Columns(s)) =
                    b.widget.as_mut().map(Arc::make_mut)
                {
                    s.panels.clear();
                }
                b
            });
            let mut out = self.choose(shell, label, block_summary);
            if let Some(Widget::Tabs(s) | Widget::Columns(s)) =
                out.widget.as_mut().map(Arc::make_mut)
            {
                for i in 0..panels.base.len() {
                    let p = panels.map(|ps| &ps[i]);
                    s.panels.push(match p.automatic() {
                        Some(side) => p.take(side).clone(),
                        None => self.page(p),
                    })
                }
            }
            return out;
        }
        let side = v.automatic().unwrap_or_else(|| {
            self.conflict(
                label,
                block_version(self.sources.local, v.local),
                block_version(self.sources.remote, v.remote),
            )
        });
        v.take(side).clone()
    }
}

fn union(v: Three<&BTreeSet<Id>>) -> BTreeSet<Id> {
    v.local
        .union(v.remote)
        .filter(|&id| !v.base.contains(id) || (v.local.contains(id) && v.remote.contains(id)))
        .copied()
        .collect()
}

// Items outside the common spine are kept in their original insertion
// runs, attached to the previous shared item. Sorting simultaneous runs by
// their first UUID makes the result independent of who initiated a sync.
fn insertions(ids: &[Id], common: &BTreeSet<Id>) -> BTreeMap<Option<Id>, Vec<Id>> {
    let mut runs = BTreeMap::<_, Vec<_>>::new();
    let mut previous = None;
    for &id in ids {
        if common.contains(&id) {
            previous = Some(id);
        } else {
            runs.entry(previous).or_default().push(id);
        }
    }
    runs
}

fn moved(base: &[Id], side: &[Id]) -> BTreeSet<Id> {
    let index: BTreeMap<_, _> = base.iter().enumerate().map(|(n, &id)| (id, n)).collect();
    let mut changed = BTreeSet::new();
    let mut maximum = 0;
    let mut minimum = usize::MAX;
    for id in side {
        if let Some(&i) = index.get(id) {
            if i < maximum {
                changed.insert(*id);
            }
            maximum = maximum.max(i);
        }
    }
    for id in side.iter().rev() {
        if let Some(&i) = index.get(id) {
            if i > minimum {
                changed.insert(*id);
            }
            minimum = minimum.min(i);
        }
    }
    changed
}

type Combine<'a, T> = fn(&mut Merge<'a>, Three<&T>, &str) -> T;
impl<'a> Merge<'a> {
    fn order(
        &mut self,
        spine: Three<Vec<Id>>,
        label: &str,
        describe: impl Fn(&[Id]) -> String,
    ) -> Vec<Id> {
        if let Some(side) = spine.automatic() {
            return spine.take(side);
        }
        if spine.base.len() != spine.local.len() {
            // A shared creation has no base position to compare against.
            return self.choose(spine, label, |ids| describe(ids));
        }
        // For permutations of the same IDs, split at each prefix containing
        // exactly the same members on all sides. Moves in separate ranges
        // never conflict (e.g. one person swaps A/B, another swaps C/D).
        let positions: BTreeMap<_, _> = spine
            .base
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        let (mut start, mut limit) = (0, 0);
        let mut result = Vec::with_capacity(spine.base.len());
        for i in 0..spine.base.len() {
            limit = limit
                .max(positions[&spine.local[i]])
                .max(positions[&spine.remote[i]]);
            if i == limit {
                let part = Three {
                    base: &spine.base[start..=i],
                    local: &spine.local[start..=i],
                    remote: &spine.remote[start..=i],
                };
                result.extend_from_slice(self.choose(part, label, |ids| describe(ids)));
                start = i + 1;
            }
        }
        result
    }

    fn sequence<T: PartialEq + Clone>(
        &mut self,
        v: Three<&[T]>,
        id: impl Fn(&T) -> Id,
        label: &str,
        summary: impl Fn(&T) -> String,
        combine: Option<Combine<'a, T>>,
    ) -> Vec<T> {
        if let Some(side) = v.automatic() {
            return v.take(side).to_vec();
        }
        let ids = v.map(|items| items.iter().map(&id).collect::<Vec<_>>());
        let maps = v.map(|items| items.iter().map(|t| (id(t), t)).collect::<BTreeMap<_, _>>());
        if maps.base.len() != v.base.len()
            || maps.local.len() != v.local.len()
            || maps.remote.len() != v.remote.len()
        {
            self.incompatible = true;
            return v.local.to_vec();
        }
        let maps = Three {
            base: &maps.base,
            local: &maps.local,
            remote: &maps.remote,
        };
        let common: BTreeSet<_> = maps
            .local
            .keys()
            .filter(|&k| maps.remote.contains_key(k))
            .copied()
            .collect();
        let spine = Three {
            base: &ids.base,
            local: &ids.local,
            remote: &ids.remote,
        }
        .map(|list| {
            list.iter()
                .filter(|&k| common.contains(k))
                .copied()
                .collect::<Vec<_>>()
        });
        let describe_order = |order: &[Id]| {
            order
                .iter()
                .take(4)
                .filter_map(|id| maps.local.get(id))
                .map(|item| brief(&summary(item)))
                .collect::<Vec<_>>()
                .join(" → ")
        };
        let order = self.order(spine, &format!("{label} · Order"), describe_order);
        let mut left = insertions(&ids.local, &common);
        let mut right = insertions(&ids.remote, &common);
        let local_moves = moved(&ids.base, &ids.local);
        let remote_moves = moved(&ids.base, &ids.remote);
        let mut values = BTreeMap::new();
        for key in keys(maps) {
            let versions = maps.map(|m| m.get(&key).copied());
            let item = if versions.base.is_some()
                && (versions.remote.is_none() && local_moves.contains(&key)
                    || versions.local.is_none() && remote_moves.contains(&key))
            {
                let describe = |v: Option<&T>| {
                    v.map_or_else(|| "Deleted".into(), |t| format!("Moved · {}", summary(t)))
                };
                let side =
                    self.conflict(label, describe(versions.local), describe(versions.remote));
                versions.take(side).cloned()
            } else {
                self.item(versions, label, &summary, |ctx, changes| {
                    if let Some(f) = combine {
                        f(ctx, changes, label)
                    } else {
                        ctx.choose(changes, label, |v| summary(v)).clone()
                    }
                })
            };
            if let Some(value) = item {
                values.insert(key, value);
            }
        }
        let mut merged = Vec::with_capacity(values.len());
        for anchor in std::iter::once(None).chain(order.into_iter().map(Some)) {
            if let Some(value) = anchor.and_then(|id| values.remove(&id)) {
                merged.push(value);
            }
            let mut runs = [
                left.remove(&anchor).unwrap_or_default(),
                right.remove(&anchor).unwrap_or_default(),
            ];
            runs.sort();
            merged.extend(
                runs.into_iter()
                    .flatten()
                    .filter_map(|id| values.remove(&id)),
            );
        }
        self.incompatible |= !values.is_empty();
        merged
    }
}

impl Merge<'_> {
    fn library(&mut self, v: Three<&Library>) -> Library {
        if let Some(side) = v.automatic() {
            return v.take(side).clone();
        }
        let mut out = v.local.clone();
        out.name = self
            .choose(v.map(|s| &s.name), "Workspace name", |s| brief(s))
            .clone();
        // An import is a permanent event, even if a user later deletes the
        // copied pages. Independent imports must both remain in the ledger.
        out.merged_sources.extend(&v.remote.merged_sources);
        out.workspace_id = v.base.workspace_id;
        out.favorites = union(v.map(|s| &s.favorites));
        out.trashed_databases = union(v.map(|s| &s.trashed_databases));
        out.searches = self.map(
            v.map(|s| &s.searches),
            |_| "Saved search".into(),
            |s| format!("{} · {}", s.name, s.query),
        );
        out.templates = self.map(
            v.map(|s| &s.templates),
            |_| "Template".into(),
            |s| s.name.clone(),
        );
        let location = |id: &Option<Id>| id.map_or_else(|| "None".into(), |id| id.to_string());
        out.ai_prompt = self.choose(v.map(|s| s.ai_prompt), "AI system prompt", location);
        out.inbox = self.choose(v.map(|s| s.inbox), "Quick capture inbox", location);
        out.journal.folder = self.choose(v.map(|s| s.journal.folder), "Journal folder", location);
        out.journal.pattern =
            self.choose(v.map(|s| s.journal.pattern), "Daily note template", |p| {
                format!("{p:?}")
            });
        out.journal.days = self.map(
            v.map(|s| &s.journal.days),
            |day| format!("Daily note · {day}"),
            ToString::to_string,
        );
        out.automations.rules = self.sequence(
            v.map(|s| s.automations.rules.as_slice()),
            |r| r.id,
            "Automations",
            |r| r.name.clone(),
            Some(Self::rule),
        );
        out.automations.history = merge_history(v.map(|s| s.automations.history.as_slice()));
        out
    }

    fn rule(&mut self, v: Three<&Rule>, label: &str) -> Rule {
        if v.local.trigger != v.remote.trigger || v.local.database != v.remote.database {
            return self.choose(v, label, |r| r.name.clone()).clone();
        }
        let mut result = self.choose(
            v.map(|rule| {
                let mut r = rule.clone();
                r.last.clear();
                r
            }),
            label,
            |r| r.name.clone(),
        );
        for (&k, &stamp) in v.local.last.iter().chain(&v.remote.last) {
            result
                .last
                .entry(k)
                .and_modify(|v| *v = (*v).max(stamp))
                .or_insert(stamp);
        }
        result
    }

    fn view(&mut self, v: Three<&View>, label: &str) -> View {
        let mut result = self.choose(
            v.map(|view| {
                let mut view = view.clone();
                view.columns.clear();
                view
            }),
            label,
            |view| format!("{} · {}", view.name, view.layout.label()),
        );
        result.columns = self.sequence(
            v.map(|view| view.columns.as_slice()),
            |id| *id,
            &format!("{} · Visible columns", v.base.name),
            ToString::to_string,
            None,
        );
        result
    }

    fn collection(&mut self, v: Three<&Collection>, workspace: Three<&Workspace>) -> Collection {
        let name = brief(&v.base.name);
        let mut db = v.local.clone();
        db.name = self
            .choose(
                v.map(|d| &d.name),
                &format!("{name} · Database name"),
                |s| brief(s),
            )
            .clone();
        db.icon = self
            .choose(v.map(|d| &d.icon), &format!("{name} · Icon"), |i| {
                i.as_deref().map_or_else(|| "No icon".into(), brief)
            })
            .clone();
        (db.parent, db.position) = self.choose(
            v.map(|d| (d.parent, d.position)),
            &format!("{name} · Location"),
            |(parent, pos)| format!("{parent:?} · Position {pos}"),
        );
        db.properties = self.sequence(
            v.map(|d| d.properties.as_slice()),
            |p| p.id,
            &format!("{name} · Properties"),
            |p| format!("{} · {}", p.name, p.kind.label()),
            None,
        );
        db.views = self.sequence(
            v.map(|d| d.views.as_slice()),
            |view| view.id,
            &format!("{name} · Views"),
            |view| view.name.clone(),
            Some(Self::view),
        );
        let records = v.map(|db| &db.records);
        db.records = keys(records)
            .into_iter()
            .filter_map(|row| {
                let cells = records.map(|m| m.get(&row));
                if let Some(&side) = self.removed_records.get(&row) {
                    return cells.take(side).cloned().map(|values| (row, values));
                }
                let label = format!("{name} · {}", workspace.base.item_name(row));
                let values = self.item(
                    cells,
                    &label,
                    |r| format!("{} fields", r.len()),
                    |ctx, versions| ctx.cells(versions, v, workspace, &label),
                );
                values.map(|value| (row, value))
            })
            .collect();
        let parents = v.map(|db| &db.tracking.parents);
        db.tracking.parents = keys(parents)
            .into_iter()
            .filter_map(|id| {
                let parent = self.map_value(
                    parents.map(|m| m.get(&id)),
                    || format!("{name} · Parent of {}", workspace.base.item_name(id)),
                    |id| workspace.base.item_name(*id).to_owned(),
                )?;
                Some((id, parent))
            })
            .collect();
        let layout = v.map(|db| &db.tracking.layout);
        let out = &mut db.tracking.layout;
        out.order = self.sequence(
            layout.map(|l| l.order.as_slice()),
            |id| *id,
            &format!("{name} · Property order"),
            ToString::to_string,
            None,
        );
        out.two_columns = self.choose(layout.map(|l| l.two_columns), &name, ToString::to_string);
        out.hide_empty = self.choose(layout.map(|l| l.hide_empty), &name, ToString::to_string);
        out.hide_related = self.choose(layout.map(|l| l.hide_related), &name, ToString::to_string);
        self.stamps(&mut db, v);
        db
    }

    fn cells(
        &mut self,
        versions: Three<&BTreeMap<Id, Value>>,
        db: Three<&Collection>,
        workspace: Three<&Workspace>,
        label: &str,
    ) -> BTreeMap<Id, Value> {
        let mut cells = BTreeMap::new();
        for id in keys(versions) {
            let values = versions.map(|fields| fields.get(&id));
            let side = if let Some(side) = values.automatic() {
                side
            } else {
                // Never ask the user to choose between two edit times.
                // Recreate generated cells from merged stamps below.
                let fields = [
                    db.local.property(id),
                    db.remote.property(id),
                    db.base.property(id),
                ];
                let Some(field) = fields
                    .into_iter()
                    .flatten()
                    .find(|p| !p.kind.is_automatic())
                else {
                    continue;
                };
                let describe = |cell: Option<&Value>, source: &Collection, w: &Workspace| {
                    cell.map_or_else(
                        || "Cleared".into(),
                        |value| {
                            let field = source.property(id).unwrap_or(field);
                            value.display_with_pages(&field.options, &w.pages)
                        },
                    )
                };
                self.conflict(
                    &format!("{label} · {}", field.name),
                    describe(values.local, db.local, workspace.local),
                    describe(values.remote, db.remote, workspace.remote),
                )
            };
            if let Some(value) = values.take(side) {
                cells.insert(id, value.clone());
            }
        }
        cells
    }

    fn stamps(&mut self, db: &mut Collection, v: Three<&Collection>) {
        let sources = [&v.base.tracking, &v.local.tracking, &v.remote.tracking];
        let tracking = &mut db.tracking;
        tracking.next = sources.iter().map(|t| t.next).max().unwrap_or_default();
        tracking.stamps.clear();
        let mut used = BTreeSet::new();
        let mut rows: Vec<_> = db.records.keys().copied().collect();
        // Keep pre-existing record numbers. Concurrent additions starting
        // from the same counter are assigned distinct numbers by stable ID.
        rows.sort_by_key(|row| !v.base.records.contains_key(row));
        for id in rows {
            let mut stamps = sources.iter().filter_map(|s| s.stamps.get(&id));
            let Some(mut stamp) = stamps.next().copied() else {
                continue;
            };
            for other in stamps {
                stamp.edited = stamp.edited.max(other.edited);
                stamp.created = stamp.created.min(other.created);
            }
            tracking.next = tracking.next.max(stamp.number);
            if !used.insert(stamp.number) {
                let Some(number) = tracking.next.checked_add(1) else {
                    self.incompatible = true;
                    return;
                };
                tracking.next = number;
                stamp.number = number;
                used.insert(number);
            }
            tracking.stamps.insert(id, stamp);
        }
        // initialize_automatic also creates missing stamps using local time.
        // Only refresh existing stamps, so repeated previews are identical.
        if tracking.stamps.len() == db.records.len() {
            db.initialize_automatic();
        }
    }
}

fn merge_history(v: Three<&[Run]>) -> Vec<Run> {
    if let Some(side) = v.automatic() {
        return v.take(side).to_vec();
    }
    let mut history: Vec<_> = v
        .local
        .iter()
        .filter(|run| !v.base.contains(run) || v.remote.contains(run))
        .cloned()
        .collect();
    for run in v.remote {
        if !v.base.contains(run) && !history.contains(run) {
            history.push(run.clone());
        }
    }
    history.sort_by(|a, b| {
        (
            a.at, a.rule, a.record, &a.name, &a.message, a.database, a.success,
        )
            .cmp(&(
                b.at, b.rule, b.record, &b.name, &b.message, b.database, b.success,
            ))
    });
    history.drain(..history.len().saturating_sub(200));
    history
}

// The editor records paired relations on both ends. Taking independently
// valid cells from each device must not create an asymmetric link.
fn connected(w: &Workspace) -> bool {
    for db in w.collections.values() {
        for property in db.properties.iter().filter(|p| p.inverse.is_some()) {
            let Some(target) = property
                .relation_target
                .and_then(|id| w.collections.get(&id))
            else {
                return false;
            };
            let inverse = property.inverse.unwrap();
            for (id, row) in &db.records {
                let Some(Value::Relation(links)) = row.get(&property.id) else {
                    continue;
                };
                for to in links {
                    let reverse = target.records.get(to).and_then(|cells| cells.get(&inverse));
                    if !matches!(reverse,Some(Value::Relation(ids)) if ids.contains(id)) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn detached_records(input: Three<&Workspace>, merged: &Workspace) -> bool {
    input.base.collections.iter().any(|(id, db)| {
        let owns = |w: &Workspace, row: &Id| {
            w.collections
                .get(id)
                .is_some_and(|db| db.records.contains_key(row))
        };
        db.records.keys().any(|row| {
            merged.pages.contains_key(row)
                && !owns(merged, row)
                && [input.local, input.remote]
                    .iter()
                    .all(|w| !w.pages.contains_key(row) || owns(w, row))
        })
    })
}

pub(crate) fn merge(
    base: &Workspace,
    local: &Workspace,
    remote: &Workspace,
    choices: &[Option<Side>],
) -> Result<Plan> {
    base.validate()?;
    local.validate()?;
    remote.validate()?;
    let v = Three {
        base,
        local,
        remote,
    };
    if let Some(side) = v.automatic() {
        return Ok(Plan {
            workspace: v.take(side).clone(),
            conflicts: Vec::new(),
            whole: false,
        });
    }
    let mut ctx = Merge {
        sources: v,
        choices,
        conflicts: Vec::new(),
        removed_records: BTreeMap::new(),
        incompatible: false,
    };
    ctx.record_deletions(v);
    let pages = v.map(|w| &w.pages);
    let collections = v.map(|w| &w.collections);
    let mut workspace = Workspace::default();
    for id in keys(pages) {
        let input = pages.map(|m| m.get(&id));
        let page = if let Some(&side) = ctx.removed_records.get(&id) {
            input.take(side).cloned()
        } else {
            ctx.item(
                input,
                &format!("Page · {}", base.item_name(id)),
                page_summary,
                Merge::page,
            )
        };
        if let Some(page) = page {
            workspace.pages.insert(id, page);
        }
    }
    for id in keys(collections) {
        let input = collections.map(|m| m.get(&id));
        let db = if let Some(versions) = input.present()
            && !ctx.removed_records.is_empty()
            && versions
                .base
                .records
                .keys()
                .any(|row| ctx.removed_records.contains_key(row))
        {
            Some(ctx.collection(versions, v))
        } else {
            ctx.item(
                input,
                &format!("Database · {}", base.item_name(id)),
                |d| format!("{} · {} records", d.name, d.records.len()),
                |ctx, versions| ctx.collection(versions, v),
            )
        };
        if let Some(db) = db {
            workspace.collections.insert(id, db);
        }
    }
    workspace.library = ctx.library(v.map(|w| &w.library));
    // A valid page and valid table can still combine into an invalid graph
    // (e.g. two different pages each moved under the other). Don't repair
    // by dropping links or pages. Require an explicit whole-workspace choice.
    if ctx.incompatible
        || workspace.validate().is_err()
        || !connected(&workspace)
        || detached_records(v, &workspace)
    {
        let summary = |w: &Workspace| {
            format!(
                "{} pages · {} databases",
                w.pages.len(),
                w.collections.len()
            )
        };
        return Ok(Plan {
            workspace: local.clone(),
            whole: true,
            conflicts: vec![Conflict {
                label: "These changes cannot be combined safely. Choose one complete workspace."
                    .into(),
                local: summary(local),
                remote: summary(remote),
            }],
        });
    }
    Ok(Plan {
        workspace,
        conflicts: ctx.conflicts,
        whole: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use parchment_core::database::{PropertyKind, Schedule};
    use parchment_core::model::{Attachment, RichText, SavedSearch, new_id};

    #[test]
    fn long_conflict_previews_include_the_changed_words() {
        let prefix = "繰り返し ".repeat(60);
        let (a, b) = excerpts(&format!("{prefix}Friday"), &format!("{prefix}Sunday"));
        assert!(a.ends_with("Friday") && b.ends_with("Sunday"));
        assert!(a.chars().count() <= 102);
    }

    fn text(value: &str) -> Block {
        let mut b = Block::of(BlockKind::Paragraph);
        b.text = RichText::from_plain(value);
        b
    }

    fn notes(names: &[&str]) -> (Workspace, Id) {
        let mut base = Workspace::default();
        let id = base.add_page("Draft", None);
        base.pages.get_mut(&id).unwrap().blocks = names.iter().map(|s| text(s)).collect();
        (base, id)
    }

    fn combined(base: &Workspace, local: &Workspace, remote: &Workspace) -> Workspace {
        let plan = merge(base, local, remote, &[]).unwrap();
        assert!(
            !plan.whole && plan.conflicts.is_empty(),
            "{:?}",
            plan.conflicts
        );
        let other = merge(base, remote, local, &[]).unwrap();
        assert_eq!(plan.workspace, other.workspace);
        plan.workspace.validate().unwrap();
        plan.workspace
    }

    #[test]
    fn conflicting_block_selections_show_only_their_own_excerpts() -> Result<()> {
        let (mut base, source) = notes(&["Alpha", "Beta", "Private"]);
        let host = base.add_page("Agenda", None);
        base.pages.get_mut(&host).unwrap().blocks[0].kind =
            BlockKind::PageEmbed { page: Some(source) };
        let mut a = base.clone();
        let mut b = base.clone();
        for (side, i) in [(&mut a, 0), (&mut b, 1)] {
            side.pages.get_mut(&host).unwrap().blocks[0]
                .embedded_blocks
                .push(base.pages[&source].blocks[i].id);
        }
        let plan = merge(&base, &a, &b, &[Some(Side::Remote)])?;
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].local, "Draft · Block 1 Alpha");
        assert_eq!(plan.conflicts[0].remote, "Draft · Block 2 Beta");
        assert_eq!(plan.workspace.pages[&host], b.pages[&host]);
        Ok(())
    }

    #[test]
    fn mind_map_delete_vs_edit_keeps_the_contents_and_node_in_one_choice() -> Result<()> {
        let (mut base, id) = notes(&["Root"]);
        let page = base.pages.get_mut(&id).unwrap();
        let root = page.mind_map.insert(MindMap::default()).root;
        let branch = page.add_map_node(root, text("Idea")).unwrap();
        let mut deleted = base.clone();
        assert!(deleted.pages.get_mut(&id).unwrap().remove_map_node(branch));
        let mut edited = base.clone();
        edited.pages.get_mut(&id).unwrap().blocks[1].text = RichText::from_plain("Revision");
        let plan = merge(&base, &deleted, &edited, &[Some(Side::Remote)])?;
        assert!(!plan.whole);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.workspace, edited);
        let plan = merge(&base, &edited, &deleted, &[Some(Side::Remote)])?;
        assert_eq!(plan.workspace, deleted);
        // Edits to surviving nodes do not require a choice.
        let mut other = base.clone();
        other.pages.get_mut(&id).unwrap().blocks[0].text = RichText::from_plain("New root");
        let page = &combined(&base, &deleted, &other).pages[&id];
        assert_eq!(page.blocks[0].text.plain(), "New root");
        assert_eq!(page.mind_map.as_ref().unwrap().nodes.len(), 1);
        Ok(())
    }

    #[test]
    fn disjoint_edits_and_additions_survive_in_both_directions() {
        let (base, id) = notes(&["A", "B", "C"]);
        let (mut a, mut b) = (base.clone(), base.clone());
        let p = a.pages.get_mut(&id).unwrap();
        p.title = "Revised".into();
        p.blocks[0].text = RichText::from_plain("α");
        p.blocks.insert(1, text("local"));
        let other = a.add_page("Another", Some(id));
        let p = b.pages.get_mut(&id).unwrap();
        p.wide = true;
        p.blocks[1].text = RichText::from_plain("β");
        p.blocks.insert(1, text("remote"));
        p.blocks.pop();
        let result = combined(&base, &a, &b);
        assert!(result.pages.contains_key(&other));
        let page = &result.pages[&id];
        assert_eq!(page.title, "Revised");
        assert!(page.wide);
        let order = page
            .blocks
            .iter()
            .map(|b| b.text.plain())
            .collect::<Vec<_>>();
        assert!(
            order.as_slice() == ["α", "local", "remote", "β"]
                || order.as_slice() == ["α", "remote", "local", "β"]
        );
        assert_eq!(combined(&base, &a, &a), a);
        assert_eq!(combined(&base, &base, &b), b);
    }

    #[test]
    fn independent_changes_to_nested_blocks_keep_original_media() {
        let (mut base, id) = notes(&["start"]);
        let mut file = Block::of(BlockKind::File);
        let media = Arc::new(Attachment {
            name: "report.pdf".into(),
            bytes: vec![12; 128 * 1024].into(),
        });
        file.attachment = Some(media.clone());
        let first = file.id;
        let last = text("end");
        let second = last.id;
        base.pages.get_mut(&id).unwrap().blocks = vec![Block::in_layout(vec![file, last])];
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages
            .get_mut(&id)
            .unwrap()
            .visit_blocks_mut(&mut |block| {
                if block.id == first {
                    block.text = RichText::from_plain("caption");
                }
            });
        b.pages
            .get_mut(&id)
            .unwrap()
            .visit_blocks_mut(&mut |block| {
                if block.id == second {
                    block.text = RichText::from_plain("conclusion");
                }
            });
        let merged = combined(&base, &a, &b);
        let page = &merged.pages[&id];
        let file = page.find_block(|b| b.id == first).unwrap();
        assert_eq!(file.text.plain(), "caption");
        assert!(Arc::ptr_eq(&media, file.attachment.as_ref().unwrap()));
        assert_eq!(
            page.find_block(|b| b.id == second).unwrap().text.plain(),
            "conclusion"
        );
    }

    #[test]
    fn moving_a_block_and_editing_it_are_compatible_but_two_orders_need_a_choice() -> Result<()> {
        let (base, id) = notes(&["A", "B", "C"]);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages.get_mut(&id).unwrap().blocks.rotate_right(1);
        b.pages.get_mut(&id).unwrap().blocks[2].text = RichText::from_plain("Edited C");
        assert_eq!(
            combined(&base, &a, &b).pages[&id].blocks[0].text.plain(),
            "Edited C"
        );
        b.pages.get_mut(&id).unwrap().blocks.swap(0, 1);
        let preview = merge(&base, &a, &b, &[])?;
        assert_eq!(preview.conflicts.len(), 1);
        assert!(preview.conflicts[0].label.contains("Order"));
        let chose_b = merge(&base, &a, &b, &[Some(Side::Remote)])?;
        assert_eq!(chose_b.conflicts, preview.conflicts);
        assert_eq!(chose_b.workspace.pages[&id].blocks, b.pages[&id].blocks);
        Ok(())
    }

    #[test]
    fn overlapping_edits_delete_and_title_have_stable_separate_choices() -> Result<()> {
        let (base, id) = notes(&["A", "B", "C"]);
        let (mut a, mut b) = (base.clone(), base.clone());
        for (w, name) in [(&mut a, "Mine"), (&mut b, "Theirs")] {
            let p = w.pages.get_mut(&id).unwrap();
            p.title = name.into();
            p.blocks[0].text = RichText::from_plain(format!("{name} body"));
        }
        a.pages.get_mut(&id).unwrap().blocks.remove(1);
        b.pages.get_mut(&id).unwrap().blocks[1].text = RichText::from_plain("New B");
        let plan = merge(&base, &a, &b, &[])?;
        assert_eq!(plan.conflicts.len(), 3);
        assert_eq!(plan.workspace, a);
        let choices = plan
            .conflicts
            .iter()
            .map(|c| match c.remote.as_str() {
                "New B" | "Theirs" => Some(Side::Remote),
                _ => Some(Side::Local),
            })
            .collect::<Vec<_>>();
        let review = merge(&base, &a, &b, &choices)?;
        assert_eq!(review.conflicts, plan.conflicts);
        let page = &review.workspace.pages[&id];
        assert_eq!(page.title, "Theirs");
        assert_eq!(page.blocks[0].text.plain(), "Mine body");
        assert_eq!(page.blocks[1].text.plain(), "New B");
        assert_eq!(page.blocks[2], base.pages[&id].blocks[2]);
        Ok(())
    }

    #[test]
    fn moving_an_item_conflicts_with_its_removal() -> Result<()> {
        let (base, id) = notes(&["A", "B", "C"]);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages.get_mut(&id).unwrap().blocks.remove(0);
        b.pages.get_mut(&id).unwrap().blocks.rotate_left(1);
        let plan = merge(&base, &a, &b, &[])?;
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.workspace, a);
        assert_eq!(merge(&base, &a, &b, &[Some(Side::Remote)])?.workspace, b);
        Ok(())
    }

    #[test]
    fn page_deletion_vs_edit_requires_review_but_removals_of_unchanged_items_do_not() -> Result<()>
    {
        let (mut base, id) = notes(&["A"]);
        let other = base.add_page("Other", None);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages.clear();
        b.pages.get_mut(&id).unwrap().title = "Edited".into();
        let plan = merge(&base, &a, &b, &[Some(Side::Remote)])?;
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.workspace.pages[&id].title, "Edited");
        assert!(!plan.workspace.pages.contains_key(&other));
        Ok(())
    }

    #[test]
    fn automatic_times_do_not_conflict_when_different_cells_change() -> Result<()> {
        let mut base = Workspace::default();
        let mut db = Collection::new("Expenses");
        let id = db.id;
        let a = db.add_property("Spent", PropertyKind::Number);
        let b = db.add_property("Budget", PropertyKind::Number);
        let edited = db.add_property("Edited", PropertyKind::Edited);
        let created = db.add_property("Created", PropertyKind::Created);
        let row = db.add_record(&mut base.pages, "Supplies");
        let start = db.tracking.edited(row).unwrap();
        base.collections.insert(id, db);
        let with_change = |field, value, minutes| {
            let mut w = base.clone();
            w.collections
                .get_mut(&id)
                .unwrap()
                .records
                .get_mut(&row)
                .unwrap()
                .insert(field, Value::Number(value));
            w.track_edits(&base, start + TimeDelta::minutes(minutes));
            w
        };
        let local = with_change(a, 14., 1);
        let remote = with_change(b, 100., 2);
        let merged = combined(&base, &local, &remote);
        let fields = &merged.collections[&id].records[&row];
        assert_eq!(fields[&a], Value::Number(14.));
        assert_eq!(fields[&b], Value::Number(100.));
        assert_eq!(fields[&created], Value::Schedule(Schedule::at(start)));
        assert_eq!(
            fields[&edited],
            Value::Schedule(Schedule::at(start + TimeDelta::minutes(2)))
        );
        let remote = with_change(a, 55., 3);
        let plan = merge(&base, &local, &remote, &[Some(Side::Remote)])?;
        assert_eq!(plan.conflicts.len(), 1);
        assert!(plan.conflicts[0].label.contains("Spent"));
        assert_eq!(
            plan.workspace.collections[&id].records[&row][&a],
            Value::Number(55.)
        );
        Ok(())
    }

    #[test]
    fn concurrent_new_records_and_columns_merge_with_unique_auto_ids() {
        let mut base = Workspace::default();
        let mut db = Collection::new("Projects");
        let id = db.id;
        let auto = db.add_property("Number", PropertyKind::AutoId);
        db.add_record(&mut base.pages, "Existing");
        base.collections.insert(id, db);
        let create = |name: &str| {
            let mut w = base.clone();
            let db = w.collections.get_mut(&id).unwrap();
            db.add_record(&mut w.pages, name);
            db.add_property(name, PropertyKind::Text);
            w
        };
        let local = create("First");
        let remote = create("Second");
        let merged = combined(&base, &local, &remote);
        let db = &merged.collections[&id];
        assert_eq!(db.records.len(), 3);
        assert_eq!(db.tracking.next, 3);
        for n in 1..=3 {
            assert!(
                db.records
                    .values()
                    .any(|fields| fields[&auto] == Value::Number(f64::from(n)))
            );
        }
        assert_eq!(db.properties.len(), 4);
        for view in &db.views {
            assert_eq!(view.columns.len(), 4);
        }
    }

    #[test]
    fn library_changes_merge_without_losing_templates_or_favorites() -> Result<()> {
        let (mut base, id) = notes(&["A"]);
        let second = base.add_page("Other", None);
        base.library.favorites.insert(id);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.library.favorites.remove(&id);
        a.library.inbox = Some(id);
        let template = a.save_template(id, "Copy", false)?;
        b.library.favorites.insert(second);
        let search = new_id();
        b.library.searches.insert(
            search,
            SavedSearch {
                name: "Pinned".into(),
                query: "tag".into(),
            },
        );
        let merged = combined(&base, &a, &b);
        assert_eq!(merged.library.favorites, BTreeSet::from([second]));
        assert_eq!(merged.library.inbox, Some(id));
        assert_eq!(
            merged.library.templates[&template],
            a.library.templates[&template]
        );
        assert_eq!(
            merged.library.searches[&search],
            b.library.searches[&search]
        );
        Ok(())
    }

    #[test]
    fn incompatible_page_moves_and_invalid_resolutions_require_a_fresh_whole_workspace_choice()
    -> Result<()> {
        let (mut base, first) = notes(&["one"]);
        let second = base.add_page("Second", None);
        let third = base.add_page("Third", None);
        let (mut a, mut b) = (base.clone(), base.clone());
        assert!(a.set_parent(first, Some(second)));
        assert!(b.set_parent(second, Some(first)));
        let failed = merge(&base, &a, &b, &[Some(Side::Remote)])?;
        assert!(failed.whole);
        assert_eq!(failed.conflicts.len(), 1);
        assert_eq!(failed.workspace, a);
        assert!(a.set_parent(second, Some(third)));
        assert!(b.set_parent(first, Some(third)));
        let plan = merge(&base, &a, &b, &[])?;
        assert!(!plan.whole);
        assert_eq!(plan.conflicts.len(), 2);
        let choices = plan
            .conflicts
            .iter()
            .map(|c| {
                Some(if c.label.starts_with("Second") {
                    Side::Remote
                } else {
                    Side::Local
                })
            })
            .collect::<Vec<_>>();
        assert!(merge(&base, &a, &b, &choices)?.whole);
        Ok(())
    }

    #[test]
    fn invalid_source_never_becomes_a_review_candidate() {
        let (base, id) = notes(&["A"]);
        let mut broken = base.clone();
        broken.pages.get_mut(&id).unwrap().parent = Some(id);
        assert!(merge(&base, &base, &broken, &[]).is_err());
    }

    #[test]
    fn disjoint_reorder_ranges_can_be_composed() {
        let (base, id) = notes(&["A", "B", "C", "D"]);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages.get_mut(&id).unwrap().blocks.swap(0, 1);
        b.pages.get_mut(&id).unwrap().blocks.swap(2, 3);
        let result = combined(&base, &a, &b);
        let labels = result.pages[&id]
            .blocks
            .iter()
            .map(|b| b.text.plain())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["B", "A", "D", "C"]);
    }

    #[test]
    fn the_record_page_and_cells_remain_together_for_deletion_and_edit() -> Result<()> {
        let mut base = Workspace::default();
        let mut db = Collection::new("Projects");
        let id = db.id;
        let field = db.add_property("Cost", PropertyKind::Number);
        let row = db.add_record(&mut base.pages, "Notes");
        base.collections.insert(id, db);
        let mut a = base.clone();
        a.trash_records(id, &[row])?;
        a.delete_forever(Some(row))?;
        let mut b = base.clone();
        b.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&row)
            .unwrap()
            .insert(field, Value::Number(15.));
        b.pages.get_mut(&row).unwrap().title = "Edited".into();
        let plan = merge(&base, &a, &b, &[])?;
        assert!(!plan.whole);
        assert_eq!(plan.conflicts.len(), 1);
        assert!(!plan.workspace.pages.contains_key(&row));
        assert!(!plan.workspace.collections[&id].records.contains_key(&row));
        let keep = merge(&base, &a, &b, &[Some(Side::Remote)])?;
        assert_eq!(keep.conflicts, plan.conflicts);
        assert_eq!(keep.workspace, b);
        Ok(())
    }
    #[test]
    fn conflicting_relations_cannot_leave_ghost_reverse_links() -> Result<()> {
        let mut base = Workspace::default();
        let mut books = Collection::new("Books");
        let mut authors = Collection::new("Authors");
        let db = books.id;
        let property = books.add_relation("Author", authors.id);
        let row = books.add_record(&mut base.pages, "The Book");
        let first = authors.add_record(&mut base.pages, "First");
        let second = authors.add_record(&mut base.pages, "Second");
        base.collections.insert(authors.id, authors);
        base.collections.insert(db, books);
        base.pair_relation(db, property, None).unwrap();
        let with_author = |person| {
            let mut w = base.clone();
            w.collections
                .get_mut(&db)
                .unwrap()
                .records
                .get_mut(&row)
                .unwrap()
                .insert(property, Value::Relation(vec![person]));
            w.reconcile_relations(&base);
            assert!(connected(&w));
            w
        };
        let a = with_author(first);
        let b = with_author(second);
        assert!(merge(&base, &a, &b, &[])?.whole);
        Ok(())
    }
    #[test]
    fn replacement_file_and_caption_are_independent() {
        let (mut base, id) = notes(&["Description"]);
        base.pages.get_mut(&id).unwrap().blocks[0].kind = BlockKind::File;
        let (mut a, mut b) = (base.clone(), base.clone());
        a.pages.get_mut(&id).unwrap().blocks[0].text = RichText::from_plain("Caption");
        let file = Arc::new(Attachment {
            name: "updated.dat".into(),
            bytes: (&b"Payload"[..]).into(),
        });
        b.pages.get_mut(&id).unwrap().blocks[0].attachment = Some(file.clone());
        let merged = combined(&base, &a, &b);
        let block = &merged.pages[&id].blocks[0];
        assert_eq!(block.text.plain(), "Caption");
        assert!(Arc::ptr_eq(block.attachment.as_ref().unwrap(), &file));
    }
}
