//! Snapshot sharing for ID-keyed workspace data. The index and its values
//! detach separately, so changing one page never clones unrelated block bodies.
use super::{Arc, BTreeMap, Deserialize, Id, Serialize};
use std::collections::btree_map;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SharedMap<T>(Arc<BTreeMap<Id, Arc<T>>>);

impl<T> Default for SharedMap<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: PartialEq> PartialEq for SharedMap<T> {
    fn eq(&self, other: &Self) -> bool {
        self.shares_index(other)
            || (self.len() == other.len()
                && self
                    .iter()
                    .zip(other)
                    .all(|((a, x), (b, y))| a == b && (std::ptr::eq(x, y) || x == y)))
    }
}

impl<T> SharedMap<T> {
    pub fn shares_index(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn first_key_value(&self) -> Option<(&Id, &T)> {
        self.iter().next()
    }
    pub fn get(&self, id: &Id) -> Option<&T> {
        self.0.get(id).map(Arc::as_ref)
    }
    pub fn contains_key(&self, id: &Id) -> bool {
        self.0.contains_key(id)
    }
    pub fn keys(&self) -> btree_map::Keys<'_, Id, Arc<T>> {
        self.0.keys()
    }
    pub fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator {
        self.0.values().map(Arc::as_ref)
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl<T: Clone> SharedMap<T> {
    pub fn get_mut(&mut self, id: &Id) -> Option<&mut T> {
        Arc::make_mut(&mut self.0).get_mut(id).map(Arc::make_mut)
    }
    pub fn insert(&mut self, id: Id, value: T) -> Option<T> {
        Arc::make_mut(&mut self.0)
            .insert(id, Arc::new(value))
            .map(Arc::unwrap_or_clone)
    }
    pub fn remove(&mut self, id: &Id) -> Option<T> {
        Arc::make_mut(&mut self.0)
            .remove(id)
            .map(Arc::unwrap_or_clone)
    }
    pub fn values_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut T> {
        Arc::make_mut(&mut self.0).values_mut().map(Arc::make_mut)
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&Id, &mut T) -> bool) {
        Arc::make_mut(&mut self.0).retain(|id, v| keep(id, Arc::make_mut(v)));
    }
}

impl<T> std::ops::Index<&Id> for SharedMap<T> {
    type Output = T;
    fn index(&self, id: &Id) -> &T {
        &self.0[id]
    }
}

impl<T> FromIterator<(Id, T)> for SharedMap<T> {
    fn from_iter<I: IntoIterator<Item = (Id, T)>>(items: I) -> Self {
        Self(Arc::new(
            items.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
        ))
    }
}

impl<T> Extend<(Id, T)> for SharedMap<T> {
    fn extend<I: IntoIterator<Item = (Id, T)>>(&mut self, items: I) {
        Arc::make_mut(&mut self.0).extend(items.into_iter().map(|(k, v)| (k, Arc::new(v))));
    }
}

impl<'a, T> IntoIterator for &'a SharedMap<T> {
    type Item = (&'a Id, &'a T);
    type IntoIter =
        std::iter::Map<btree_map::Iter<'a, Id, Arc<T>>, fn((&'a Id, &'a Arc<T>)) -> Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(k, v)| (k, v.as_ref()))
    }
}
impl<'a, T: Clone> IntoIterator for &'a mut SharedMap<T> {
    type Item = (&'a Id, &'a mut T);
    type IntoIter = std::iter::Map<
        btree_map::IterMut<'a, Id, Arc<T>>,
        fn((&'a Id, &'a mut Arc<T>)) -> Self::Item,
    >;
    fn into_iter(self) -> Self::IntoIter {
        Arc::make_mut(&mut self.0)
            .iter_mut()
            .map(|(k, v)| (k, Arc::make_mut(v)))
    }
}
impl<T: Clone> IntoIterator for SharedMap<T> {
    type Item = (Id, T);
    type IntoIter = std::iter::Map<btree_map::IntoIter<Id, Arc<T>>, fn((Id, Arc<T>)) -> Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.0)
            .into_iter()
            .map(|(k, v)| (k, Arc::unwrap_or_clone(v)))
    }
}

impl<T: Clone> SharedMap<T> {
    pub fn into_values(self) -> impl Iterator<Item = T> {
        self.into_iter().map(|(_, v)| v)
    }
    pub fn get_or_default(&mut self, id: Id) -> &mut T
    where
        T: Default,
    {
        Arc::make_mut(Arc::make_mut(&mut self.0).entry(id).or_default())
    }
}

impl<T: PartialEq> SharedMap<T> {
    /// Walk the ordered indexes together. Cloned snapshots can skip equal
    /// indexes and shared values without comparing their contents.
    pub fn differences<'a>(
        &'a self,
        next: &'a Self,
        mut visit: impl FnMut(Id, Option<&'a T>, Option<&'a T>),
    ) {
        self.visit_unshared(next, |id, before, after| {
            if before != after {
                visit(id, before, after);
            }
        });
    }
}

impl<T> SharedMap<T> {
    /// Visit inserts, removals and separately owned values in key order.
    /// Callers that compare individual fields can avoid a second equality pass.
    pub(crate) fn visit_unshared<'a>(
        &'a self,
        next: &'a Self,
        mut visit: impl FnMut(Id, Option<&'a T>, Option<&'a T>),
    ) {
        if self.shares_index(next) {
            return;
        }
        let mut old = self.iter().peekable();
        for (&id, value) in next {
            while let Some((&removed, prev)) = old.next_if(|(key, _)| **key < id) {
                visit(removed, Some(prev), None);
            }
            let prev = old.next_if(|(key, _)| **key == id).map(|(_, v)| v);
            if !prev.is_some_and(|v| std::ptr::eq(v, value)) {
                visit(id, prev, Some(value));
            }
        }
        for (&id, prev) in old {
            visit(id, Some(prev), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_and_ordered_delta_match_plain_maps() {
        let plain: BTreeMap<_, _> = [1, 2, 4, 6].map(|i| (Id::from_u128(i), i as u64)).into();
        let bytes = serde_json::to_vec(&plain).unwrap();
        let old: SharedMap<u64> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(serde_json::to_vec(&old).unwrap(), bytes);
        let mut next = old.clone();
        next.remove(&Id::from_u128(1));
        next.insert(Id::from_u128(3), 3);
        *next.get_mut(&Id::from_u128(4)).unwrap() = 40;
        next.remove(&Id::from_u128(6));
        let mut edits = Vec::new();
        old.differences(&next, |id, a, b| {
            edits.push((id.as_u128(), a.copied(), b.copied()))
        });
        assert_eq!(
            edits,
            [
                (1, Some(1), None),
                (3, None, Some(3)),
                (4, Some(4), Some(40)),
                (6, Some(6), None)
            ]
        );
        assert_eq!(serde_json::to_vec(&old).unwrap(), bytes);
    }
}
