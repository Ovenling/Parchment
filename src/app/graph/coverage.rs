use super::*;
use crate::{
    database::Collection,
    model::{Block, BlockKind, Link, Marks, RichText as Body},
};

#[test]
fn large_graph_keeps_every_match_and_each_direct_neighbor() {
    let mut w = Workspace::default();
    let mut db = Collection::new("People");
    let hub = db.add_record(&mut w.pages, "Directory");
    let target = w.pages[&hub].blocks[0].id;
    let field = db.add_relation("Directory entry", db.id);
    let mut people = Vec::new();
    for i in 0..180 {
        let id = db.add_record(&mut w.pages, format!("Person {i:03}"));
        people.push(id);
        if i % 3 != 0 {
            let link = if i % 3 == 1 {
                Link::Page(hub)
            } else {
                Link::Block(target)
            };
            w.pages.get_mut(&id).unwrap().blocks[0].text = Body::with_marks(
                "Directory",
                Marks {
                    link: Some(link),
                    ..Default::default()
                },
            );
        }
        // Some records reference the same page through two different paths.
        if i % 3 == 0 || i % 5 == 0 {
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(field, Value::Relation(vec![hub]));
        }
    }
    let removed = db.add_record(&mut w.pages, "Person removed");
    w.pages.get_mut(&removed).unwrap().trashed = true;
    db.records
        .get_mut(&removed)
        .unwrap()
        .insert(field, Value::Relation(vec![hub]));
    w.collections.insert(db.id, db);
    let first = people[0];
    let last = *people.last().unwrap();
    let appendix = w.add_page("Appendix", None);
    w.pages
        .get_mut(&appendix)
        .unwrap()
        .blocks
        .push(Block::of(BlockKind::PageLink { page: Some(first) }));

    let mut graph = Graph::new(&w, Some(hub));
    for query in ["", "Person", "Directory"] {
        if !query.is_empty() {
            graph.query = query.into();
            graph.layout(Some(hub));
        }
        let mut expected: BTreeSet<_> = people.iter().copied().chain([hub]).collect();
        // Appendix is two hops away from Directory, but only one from Person 000.
        if query != "Directory" {
            expected.insert(appendix);
        }
        assert_eq!(
            graph.nodes.iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
        assert_eq!(graph.nodes.len(), expected.len());
        assert_eq!(graph.edges.len(), expected.len() - 1);
        let edge = |a: Id, b: Id| (a.min(b), a.max(b));
        let mut edges: BTreeSet<_> = people.iter().map(|&id| edge(hub, id)).collect();
        if query != "Directory" {
            edges.insert(edge(first, appendix));
        }
        for &(a, b) in &graph.edges {
            assert!(edges.remove(&edge(graph.nodes[a], graph.nodes[b])));
        }
        assert!(edges.is_empty());
        assert_eq!(graph.positions.len(), graph.nodes.len());
        assert!(graph.positions.iter().all(|p| p.is_finite()));
    }

    graph.query = "Person 179".into();
    graph.layout(Some(hub));
    assert_eq!(graph.nodes, [last, hub]);
    assert_eq!(graph.edges.len(), 1);
}

#[test]
fn large_layout_places_each_page_once_and_can_zoom_to_readable_spacing() {
    for n in [49, 65, 127, 1024, 10_000] {
        let edges: Vec<_> = (1..n).map(|i| (i, (i - 1) / 3)).collect();
        let points = arrange(n, &edges);
        assert_eq!(points[0], Vec2::ZERO);
        assert_eq!(points.len(), n);
        assert!(points.iter().all(|p| p.length() <= 1.001));
        let positions: BTreeSet<_> = points
            .iter()
            .map(|p| ((p.x * 10000.) as i32, (p.y * 10000.) as i32))
            .collect();
        assert_eq!(positions.len(), n);
        let g = Graph {
            nodes: vec![Id::nil(); n],
            ..Default::default()
        };
        // The smallest drawing scale still allows the nodes to separate.
        assert!(36. * g.max_zoom() / rings(n) as f32 > 35.);
    }
}
