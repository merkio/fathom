//! The order objects are created in: what another needs comes first, and nothing that would
//! react to rows arrives before the rows do.

use super::archive::ObjectKind;

pub(super) struct Node {
    pub name: String,
    pub kind: ObjectKind,
    pub data: bool,
    /// Names it mentions.
    pub needs: Vec<String>,
}

fn rank(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Table => 0,
        ObjectKind::Dictionary => 1,
        ObjectKind::View => 2,
        ObjectKind::MaterializedView => 3,
        ObjectKind::ViewTo => 4,
    }
}

/// Indexes of `nodes`, dependencies first. A materialized view that writes into another table
/// also waits for every table's rows, or loading them would write them twice. Cycles, which
/// only a mistaken mention can make, are broken by kind.
pub(super) fn sorted(nodes: &[Node]) -> Vec<usize> {
    let needs: Vec<Vec<usize>> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            nodes
                .iter()
                .enumerate()
                .filter(|(j, other)| {
                    *j != i
                        && (node.needs.contains(&other.name)
                            || (node.kind == ObjectKind::ViewTo && other.kind == ObjectKind::Table))
                })
                .map(|(j, _)| j)
                .collect()
        })
        .collect();
    let mut order = Vec::with_capacity(nodes.len());
    let mut placed = vec![false; nodes.len()];
    while order.len() < nodes.len() {
        let key = |i: &usize| (rank(nodes[*i].kind), &nodes[*i].name);
        let ready = (0..nodes.len())
            .filter(|i| !placed[*i] && needs[*i].iter().all(|j| placed[*j]))
            .min_by_key(key);
        let next = ready.or_else(|| (0..nodes.len()).filter(|i| !placed[*i]).min_by_key(key));
        let Some(next) = next else { break };
        placed[next] = true;
        order.push(next);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, kind: ObjectKind, needs: &[&str]) -> Node {
        Node {
            name: name.into(),
            kind,
            data: kind == ObjectKind::Table,
            needs: needs.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn names(nodes: &[Node]) -> Vec<&str> {
        sorted(nodes)
            .into_iter()
            .map(|i| nodes[i].name.as_str())
            .collect()
    }

    #[test]
    fn what_is_needed_comes_first_and_forwarding_views_come_after_all_tables() {
        use ObjectKind::{Dictionary, MaterializedView, Table, View, ViewTo};
        let nodes = [
            node("a_view", View, &["z_view"]),
            node("forward", ViewTo, &["source", "target"]),
            node("own", MaterializedView, &["source"]),
            node("z_view", View, &["source", "dict"]),
            node("source", Table, &[]),
            node("uses_dict", Table, &["dict"]),
            node("dict", Dictionary, &["source"]),
            node("target", Table, &[]),
        ];
        assert_eq!(
            names(&nodes),
            [
                "source",
                "target",
                "dict",
                "uses_dict",
                "z_view",
                "a_view",
                "own",
                "forward"
            ]
        );
    }

    #[test]
    fn a_cycle_of_mentions_still_places_everything() {
        let nodes = [
            node("b", ObjectKind::View, &["a"]),
            node("a", ObjectKind::View, &["b"]),
        ];
        assert_eq!(names(&nodes), ["a", "b"]);
    }
}
