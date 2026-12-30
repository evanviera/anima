//! Node groups: a set-up of nodes that is used like a single node, as often as
//! needed and in any look. The inside is a [`Look`] of its own, kept in the
//! project. A "Group" node stands for it, with
//!
//! * a socket for each "Input" node inside,
//! * those values of the inside that were put on show, its [`Dial`]s. Every
//!   use can set them for itself, and has those of the group until it does.
//!
//! To work out a picture, groups are taken apart into ordinary nodes first.
//! Nothing after that has to know about them.

use super::{Kind, Link, Look, Looks, Node, Param, Source, Value};
use crate::doc::{new_id, Project, Shot};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

/// Pictures that a node group can take in.
pub const SOCKETS: usize = 8;
/// Groups in groups multiply. Past this many nodes a damaged or careless
/// project would take forever.
const MOST: usize = 20_000;

/// Which node group a node stands for, and which of its dials were set here.
/// The values themselves are those of the node, in the same order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Use {
    pub id: u64,
    pub keys: Vec<String>,
}

/// A value of a node inside that is on show outside.
#[derive(Clone, Debug, PartialEq)]
pub struct Dial {
    /// Name in files, and for the uses to find it by. It never changes.
    pub key: String,
    pub name: String,
    /// The node inside.
    pub node: u64,
    /// The key of the value there.
    pub of: String,
}

/// A value the way it is shown on a node.
pub struct Shown<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub param: &'static Param,
    pub value: &'a Value,
    /// Set on this node. Otherwise it comes from the group.
    pub own: bool,
}

type Groups = [Arc<Look>];

fn find(groups: &Groups, id: u64) -> Option<&Arc<Look>> {
    groups.iter().find(|g| g.id == id)
}

/// The group a node stands for.
pub fn of<'a>(node: &Node, groups: &'a Groups) -> Option<&'a Arc<Look>> {
    find(groups, node.group.as_ref()?.id)
}

/// The number of the socket that an "Input" node stands for.
pub fn slot(node: &Node) -> usize {
    match node.value("slot") {
        Some(Value::Number(k)) => k.value.max(0.0) as usize,
        _ => 0,
    }
}

/// What a node is called.
pub fn title<'a>(node: &'a Node, groups: &'a Groups) -> &'a str {
    match node.kind {
        Kind::Group if node.name.is_empty() => of(node, groups).map_or("A group that is gone", |g| &g.name),
        _ => node.title(),
    }
}

/// The sockets that take something in: the number of each, and its name.
pub fn sockets<'a>(node: &Node, groups: &'a Groups) -> Vec<(usize, &'a str)> {
    if node.kind != Kind::Group {
        return node.kind.spec().inputs.iter().map(|i| i.name).enumerate().collect();
    }
    let inside = of(node, groups).map_or(&[][..], |g| &g.nodes);
    let entries = inside.iter().filter(|n| n.kind == Kind::Entry);
    let mut out: Vec<(usize, &str)> = entries.map(|n| (slot(n), n.title())).collect();
    out.sort_by_key(|s| s.0);
    out
}

/// What a socket is for, in words. That of a group is for whatever its picture
/// goes into inside.
pub fn about(node: &Node, groups: &Groups, input: usize) -> String {
    about_within(node, groups, input, 0)
}

fn about_within(node: &Node, groups: &Groups, input: usize, deep: usize) -> String {
    let plain = node.kind.spec().inputs.get(input).map_or("", |i| i.tip);
    let Some(g) = of(node, groups).filter(|_| node.kind == Kind::Group && deep < SOCKETS) else { return plain.into() };
    let entry = g.nodes.iter().find(|n| n.kind == Kind::Entry && slot(n) == input);
    let mut from = entry.map(|n| n.id);
    // Past bends.
    for _ in 0..=g.links.len() {
        let Some(l) = from.and_then(|id| g.links.iter().find(|l| l.from == id)) else { break };
        let Some(n) = g.node(l.to) else { break };
        if n.kind == Kind::Reroute {
            from = Some(n.id);
            continue;
        }
        return format!("Goes to {} inside. {}", title(n, groups), about_within(n, groups, l.input, deep + 1));
    }
    "Is not connected to anything inside".into()
}

/// The values of a node, in the order they are shown.
pub fn shown<'a>(node: &'a Node, groups: &'a Groups) -> Vec<Shown<'a>> {
    if node.kind != Kind::Group {
        let params = node.kind.spec().params.iter().zip(&node.values);
        return params.map(|(p, value)| Shown { key: p.key, label: p.label, param: p, value, own: true }).collect();
    }
    let Some(g) = of(node, groups) else { return Vec::new() };
    let show = |d: &'a Dial| {
        let (param, value) = behind(g, d, groups, 0)?;
        let own = node.value(&d.key).filter(|v| std::mem::discriminant(*v) == std::mem::discriminant(value));
        Some(Shown { key: &d.key, label: &d.name, param, value: own.unwrap_or(value), own: own.is_some() })
    };
    g.dials.iter().filter_map(show).collect()
}

/// What a dial turns, through as many groups as it takes.
fn behind<'a>(g: &'a Look, d: &Dial, groups: &'a Groups, deep: usize) -> Option<(&'static Param, &'a Value)> {
    let n = g.node(d.node)?;
    if n.kind != Kind::Group {
        return Some((n.kind.spec().params.iter().find(|p| p.key == d.of)?, n.value(&d.of)?));
    }
    let inner = of(n, groups).filter(|_| deep < 32)?;
    let (param, value) = behind(inner, inner.dials.iter().find(|i| i.key == d.of)?, groups, deep + 1)?;
    Some((param, n.value(&d.of).unwrap_or(value)))
}

/// A node of the group as this use has it.
fn dressed(node: &Node, group: &Look, by: &Node) -> Node {
    let mut n = node.clone();
    for d in group.dials.iter().filter(|d| d.node == node.id) {
        if let Some(v) = by.value(&d.key) {
            n.set(&d.of, v.clone());
        }
    }
    n
}

/// The id of a node in a group when that has been taken apart: `within` is the
/// "Group" node. The same every time, so that a node inside can be looked at.
pub fn inside(within: u64, node: u64) -> u64 {
    let mut h = within ^ 0x9E37_79B9_7F4A_7C15;
    for v in [node, 0x6A09_E667] {
        h = (h ^ v).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 32;
    }
    h | 1 << 63
}

/// The look with the insides of all groups in place of the "Group" nodes. A
/// bend with the id of each of them stays behind.
pub fn expanded<'a>(look: &'a Look, groups: &Groups) -> Cow<'a, Look> {
    if !look.nodes.iter().any(|n| matches!(n.kind, Kind::Group | Kind::Entry)) {
        return Cow::Borrowed(look);
    }
    let mut out = Look::empty("");
    unfold(look, groups, None, &mut Vec::new(), &mut out);
    Cow::Owned(out)
}

/// By this the finished picture knows the look of the whole film: its nodes
/// have ids as if it was a node group.
pub const FILM: u64 = 0xF11A;

/// What is done to a shot if it is not shown with all of its looks.
pub fn shown_with<'a>(project: &'a Project, shot: &'a Shot, looks: Looks) -> Option<Cow<'a, Look>> {
    match looks {
        Looks::All => whole(project, shot),
        Looks::Shot => Some(expanded(project.look_of(shot)?, &project.node_groups)),
        Looks::None => None,
    }
}

/// Everything that is done to a shot: its look and then the one of the film,
/// with the insides of all groups in place.
pub fn whole<'a>(project: &'a Project, shot: &'a Shot) -> Option<Cow<'a, Look>> {
    let (own, groups) = (project.look_of(shot), &project.node_groups);
    let Some(film) = project.look_of_film().filter(|l| l.output().is_some()) else {
        return Some(expanded(own?, groups));
    };
    let mut out = Look::empty("");
    if let Some(own) = own {
        unfold(own, groups, None, &mut Vec::new(), &mut out);
    }
    let end = out.nodes.iter_mut().find(|n| n.kind == Kind::Output);
    // The film goes on from there.
    let end = end.map(|n| {
        *n = Node { id: n.id, ..Node::new(Kind::Reroute, [0.0; 2]) };
        n.id
    });
    let own = out.nodes.len();
    let stand_in = Node { id: FILM, ..Node::new(Kind::Group, [0.0; 2]) };
    unfold(film, groups, Some(Within { id: FILM, node: &stand_in, from: [None; SOCKETS] }), &mut Vec::new(), &mut out);
    let output = Node { id: inside(FILM, FILM), ..Node::new(Kind::Output, [0.0; 2]) };
    out.links.push(Link { from: FILM, to: output.id, input: 0 });
    out.nodes.push(output);
    // What was the whole shot is now what its look made of it.
    let Some(end) = end else { return Some(Cow::Owned(out)) };
    let all = |n: &Node| n.kind == Kind::Layers && !n.muted && n.value("source") == Some(&Value::Source(Source::Shot));
    for i in (own..out.nodes.len()).filter(|i| all(&out.nodes[*i])).collect::<Vec<_>>() {
        let id = out.nodes[i].id;
        let on_paper = matches!(out.nodes[i].value("paper"), Some(Value::Number(k)) if k.value >= 0.5);
        out.nodes[i] = Node { id, ..Node::new(if on_paper { Kind::Mix } else { Kind::Reroute }, [0.0; 2]) };
        out.links.push(Link { from: end, to: id, input: on_paper as usize });
        if on_paper {
            // Paper and nothing else: there is no such group.
            let paper = Node { id: inside(id, FILM), ..Node::paper([0.0; 2]) };
            out.links.push(Link { from: paper.id, to: id, input: 0 });
            out.nodes.push(paper);
        }
    }
    Some(Cow::Owned(out))
}

/// The use that is being taken apart: its id in the result, the node with its
/// values, and what goes into its sockets.
struct Within<'a> {
    id: u64,
    node: &'a Node,
    from: [Option<u64>; SOCKETS],
}

fn unfold(look: &Look, groups: &Groups, within: Option<Within>, open: &mut Vec<u64>, out: &mut Look) {
    let id = |n: u64| within.as_ref().map_or(n, |w| inside(w.id, n));
    let bend = |id: u64| Node { id, ..Node::new(Kind::Reroute, [0.0; 2]) };
    for n in &look.nodes {
        if out.nodes.len() >= MOST {
            return;
        }
        let me = id(n.id);
        let into = |i: usize| look.input(n.id, i).map(|l| id(l.from));
        match (n.kind, &within) {
            (Kind::Entry, _) => {
                out.nodes.push(bend(me));
                let from = within.as_ref().and_then(|w| *w.from.get(slot(n))?);
                out.links.extend(from.map(|from| Link { from, to: me, input: 0 }));
            }
            // Its result is that of the group.
            (Kind::Output, Some(w)) => {
                out.nodes.push(bend(w.id));
                out.links.extend(into(0).map(|from| Link { from, to: w.id, input: 0 }));
            }
            (Kind::Group, _) => {
                let group = of(n, groups).filter(|g| !n.muted && !open.contains(&g.id));
                match group {
                    Some(g) if g.output().is_some() => {
                        let n = within.as_ref().map_or_else(|| n.clone(), |w| dressed(n, look, w.node));
                        open.push(g.id);
                        let from = std::array::from_fn(into);
                        unfold(g, groups, Some(Within { id: me, node: &n, from }), open, out);
                        open.pop();
                    }
                    Some(_) => out.nodes.push(bend(me)),
                    None => {
                        out.nodes.push(bend(me));
                        let first = (0..SOCKETS).find_map(into);
                        out.links.extend(first.map(|from| Link { from, to: me, input: 0 }));
                    }
                }
            }
            _ => {
                let links = look.links.iter().filter(|l| l.to == n.id);
                out.links.extend(links.map(|l| Link { from: id(l.from), to: me, input: l.input }));
                let n = within.as_ref().map_or_else(|| n.clone(), |w| dressed(n, look, w.node));
                out.nodes.push(Node { id: me, ..n });
            }
        }
    }
}

/// The number an "Input" node gets that joins these.
pub fn free_slot(group: &Look) -> Option<usize> {
    let taken: Vec<usize> = group.nodes.iter().filter(|n| n.kind == Kind::Entry).map(slot).collect();
    (0..SOCKETS).find(|i| !taken.contains(i))
}

/// A name that is not among the others: "Picture", "Picture 2" and so on.
fn free_name(stem: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(stem) {
        return stem.to_owned();
    }
    (2..).map(|i| format!("{stem} {i}")).find(|n| !taken(n)).expect("numbers do not end")
}

impl Look {
    /// Puts a value of a node inside on show, or takes it off again.
    pub fn show_value(&mut self, node: u64, of: &str, name: &str) {
        if let Some(i) = self.dials.iter().position(|d| d.node == node && d.of == of) {
            self.dials.remove(i);
            return;
        }
        // Never one that was used before, for uses may still have it.
        let key = format!("v{}", new_id());
        let name = free_name(name, |n| self.dials.iter().any(|d| d.name == n));
        self.dials.push(Dial { key, name, node, of: of.to_owned() });
    }
    pub fn is_shown(&self, node: u64, of: &str) -> bool {
        self.dials.iter().any(|d| d.node == node && d.of == of)
    }
    /// The groups that are used here, each once.
    fn used(&self) -> Vec<u64> {
        let mut out: Vec<u64> = self.nodes.iter().filter_map(|n| Some(n.group.as_ref()?.id)).collect();
        out.sort();
        out.dedup();
        out
    }
    /// Left, top, right and bottom of the places of all nodes.
    fn extent(nodes: &[Node]) -> [f32; 4] {
        let start = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let b = nodes
            .iter()
            .fold(start, |b, n| [b[0].min(n.pos[0]), b[1].min(n.pos[1]), b[2].max(n.pos[0]), b[3].max(n.pos[1])]);
        if nodes.is_empty() {
            [0.0; 4]
        } else {
            b
        }
    }
}

/// How far a new node is put from its neighbour.
const APART: f32 = 240.0;

impl Project {
    pub fn node_group(&self, id: u64) -> Option<&Arc<Look>> {
        find(&self.node_groups, id)
    }
    /// A look or the inside of a node group.
    pub fn graph(&self, id: u64) -> Option<&Arc<Look>> {
        self.look(id).or_else(|| self.node_group(id))
    }
    pub fn graph_mut(&mut self, id: u64) -> Option<&mut Look> {
        self.looks.iter_mut().chain(&mut self.node_groups).find(|l| l.id == id).map(Arc::make_mut)
    }
    pub fn free_node_group_name(&self, stem: &str) -> String {
        free_name(stem, |n| self.node_groups.iter().any(|g| g.name == n))
    }

    /// Whether `outer` is `inner` or has it somewhere inside.
    pub fn group_has(&self, outer: u64, inner: u64) -> bool {
        let mut todo = vec![outer];
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = todo.pop() {
            if id == inner {
                return true;
            }
            if seen.insert(id) {
                todo.extend(self.node_group(id).map_or_else(Vec::new, |g| g.used()));
            }
        }
        false
    }

    /// How often a node group is used, in looks and in other groups.
    pub fn group_uses(&self, id: u64) -> usize {
        let graphs = self.looks.iter().chain(&self.node_groups);
        graphs.flat_map(|l| &l.nodes).filter(|n| n.group.as_ref().is_some_and(|g| g.id == id)).count()
    }

    /// After a change to a group: takes away what leads to a socket or belongs
    /// to a value that is not there any more, there and wherever it is used.
    pub fn mend_group(&mut self, id: u64) {
        let Some(g) = self.node_groups.iter_mut().find(|g| g.id == id) else { return };
        Arc::make_mut(g).number_inputs();
        let gone = |g: &Look, d: &Dial| g.node(d.node).is_none();
        if g.dials.iter().any(|d| gone(g, d)) {
            let g = Arc::make_mut(g);
            let nodes: Vec<u64> = g.nodes.iter().map(|n| n.id).collect();
            g.dials.retain(|d| nodes.contains(&d.node));
        }
        let g = g.clone();
        let slots: Vec<usize> = g.nodes.iter().filter(|n| n.kind == Kind::Entry).map(slot).collect();
        let has = |key: &String| g.dials.iter().any(|d| d.key == *key);
        for l in self.looks.iter_mut().chain(&mut self.node_groups) {
            let here = |n: &Node| n.group.as_ref().is_some_and(|u| u.id == id);
            let uses: Vec<u64> = l.nodes.iter().filter(|n| here(n)).map(|n| n.id).collect();
            let loose = |k: &Link| uses.contains(&k.to) && !slots.contains(&k.input);
            let old = |n: &Node| here(n) && !n.group.iter().flat_map(|u| &u.keys).all(has);
            if l.links.iter().any(loose) || l.nodes.iter().any(old) {
                let l = Arc::make_mut(l);
                l.links.retain(|k| !loose(k));
                for n in l.nodes.iter_mut().filter(|n| uses.contains(&n.id)) {
                    let keys = n.group.iter().flat_map(|u| u.keys.clone()).filter(|k| !has(k)).collect::<Vec<_>>();
                    keys.iter().for_each(|k| n.reset(k));
                }
            }
        }
    }

    /// Takes a node group out of the project. Where it was used, pictures go
    /// on as if it had not been there.
    pub fn remove_node_group(&mut self, id: u64) {
        self.node_groups.retain(|g| g.id != id);
        for l in self.looks.iter_mut().chain(&mut self.node_groups) {
            let uses = l.nodes.iter().filter(|n| n.group.as_ref().is_some_and(|g| g.id == id));
            let uses: Vec<u64> = uses.map(|n| n.id).collect();
            if !uses.is_empty() {
                Arc::make_mut(l).remove(&uses, true);
            }
        }
    }

    /// Puts nodes of a look or a group into a new node group and one node in
    /// their place. Returns that node, or why it cannot be done.
    pub fn make_node_group(&mut self, graph: u64, picked: &[u64], name: &str) -> Result<u64, &'static str> {
        let Some(l) = self.graph(graph).cloned() else { return Err("There is no look here") };
        let fits = |n: &&Node| picked.contains(&n.id) && !matches!(n.kind, Kind::Output | Kind::Entry);
        let nodes: Vec<Node> = l.nodes.iter().filter(fits).cloned().collect();
        let within = |id: u64| nodes.iter().any(|n| n.id == id);
        if nodes.iter().all(|n| n.kind == Kind::Reroute) {
            return Err("Select the nodes that belong into the group first");
        }
        // What comes in, from top to bottom, each source once.
        let mut into: Vec<Link> = l.links.iter().filter(|k| within(k.to) && !within(k.from)).copied().collect();
        let place = |id: u64| l.node(id).map_or([0.0; 2], |n| n.pos);
        into.sort_by(|a, b| {
            let key = |k: &Link| (place(k.to)[0], place(k.to)[1] + k.input as f32);
            key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut sources: Vec<u64> = Vec::new();
        into.iter().for_each(|k| {
            if !sources.contains(&k.from) {
                sources.push(k.from)
            }
        });
        if sources.len() > SOCKETS {
            return Err("More than eight pictures would go into this group");
        }
        if sources.iter().any(|s| nodes.iter().any(|n| l.depends(*s, n.id))) {
            return Err("A node that is not selected lies between those that are");
        }
        let mut ends: Vec<u64> = l.links.iter().filter(|k| within(k.from) && !within(k.to)).map(|k| k.from).collect();
        ends.sort();
        ends.dedup();
        if ends.len() > 1 {
            return Err("A node group has one result, but several of these nodes lead out of it");
        }
        // Without a way out it is the node that no other goes on from.
        let last = |n: &&Node| n.kind != Kind::Reroute && !l.links.iter().any(|k| k.from == n.id);
        let end = ends.first().copied().or_else(|| nodes.iter().find(last).map(|n| n.id));

        let mut g = Look::empty(self.free_node_group_name(name));
        let b = Look::extent(&nodes);
        let middle = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        g.nodes = nodes.clone();
        g.links = l.links.iter().filter(|k| within(k.from) && within(k.to)).copied().collect();
        g.backdrops = l.backdrops.iter().filter(|b| picked.contains(&b.id)).cloned().collect();
        for (i, from) in sources.iter().enumerate() {
            let links: Vec<&Link> = into.iter().filter(|k| k.from == *from).collect();
            let to = l.node(links[0].to).expect("it is one of them");
            let label = sockets(to, &self.node_groups).iter().find(|s| s.0 == links[0].input).map_or("", |s| s.1);
            let label = if label.is_empty() { "Picture" } else { label };
            let taken = |n: &str| g.nodes.iter().any(|e| e.kind == Kind::Entry && e.name == n);
            let label = free_name(label, taken);
            let mut e = Node::new(Kind::Entry, [b[0] - APART, b[1] + i as f32 * 90.0]);
            (e.name, _) = (label, e.set_number("slot", i as f32));
            let e = g.add(e);
            g.links.extend(links.iter().map(|k| Link { from: e, ..**k }));
        }
        let out = g.add(Node::new(Kind::Output, [b[2] + APART, end.map_or(b[1], |e| place(e)[1])]));
        g.links.extend(end.map(|from| Link { from, to: out, input: 0 }));

        let n = Node::group(g.id, middle.map(f32::round));
        let id = n.id;
        let l = self.graph_mut(graph).expect("it was there");
        l.add(n);
        l.links.iter_mut().filter(|k| within(k.from) && !within(k.to)).for_each(|k| k.from = id);
        let slots = sources.iter().enumerate().map(|(input, from)| Link { from: *from, to: id, input });
        l.links.extend(slots);
        l.links.retain(|k| !within(k.to));
        l.nodes.retain(|n| !within(n.id));
        l.backdrops.retain(|b| !picked.contains(&b.id));
        // What was on show stays so, one step further in.
        let dials: Vec<Dial> = l.dials.iter().filter(|d| within(d.node)).cloned().collect();
        for d in dials {
            g.show_value(d.node, &d.of, &d.name);
            let key = g.dials.last().expect("just added").key.clone();
            l.dials.iter_mut().filter(|o| o.key == d.key).for_each(|o| (o.node, o.of) = (id, key.clone()));
        }
        self.node_groups.push(Arc::new(g));
        Ok(id)
    }

    /// Puts copies of the nodes in a group in the place of the node that
    /// stands for it. Returns them.
    pub fn undo_node_group(&mut self, graph: u64, node: u64) -> Option<Vec<u64>> {
        let l = self.graph(graph)?.clone();
        let n = l.node(node)?;
        let g = of(n, &self.node_groups)?.clone();
        let (inner, rest): (Vec<&Node>, Vec<&Node>) =
            g.nodes.iter().partition(|m| !matches!(m.kind, Kind::Entry | Kind::Output));
        let nodes: Vec<Node> = inner.iter().map(|m| dressed(m, &g, n)).collect();
        let b = Look::extent(&nodes);
        let by = [n.pos[0] - (b[0] + b[2]) / 2.0, n.pos[1] - (b[1] + b[3]) / 2.0].map(f32::round);
        let within = |id: u64| nodes.iter().any(|m| m.id == id);
        let links: Vec<Link> = g.links.iter().filter(|k| within(k.from) && within(k.to)).copied().collect();
        let to = self.graph_mut(graph)?;
        let ids = to.insert(nodes.clone(), &links, g.backdrops.clone(), by);
        // Where something in the group comes from, seen from outside.
        let now = |id: u64| {
            if let Some(i) = nodes.iter().position(|m| m.id == id) {
                return Some(ids[i]);
            }
            let entry = rest.iter().find(|m| m.id == id && m.kind == Kind::Entry)?;
            Some(l.input(node, slot(entry))?.from)
        };
        for k in g.links.iter().filter(|k| within(k.to) && !within(k.from)) {
            if let (Some(from), Some(end)) = (now(k.from), now(k.to)) {
                to.connect(from, end, k.input);
            }
        }
        let result = g.output().and_then(|o| now(g.input(o.id, 0)?.from));
        for k in l.links.iter().filter(|k| k.from == node) {
            if let Some(from) = result {
                to.connect(from, k.to, k.input);
            }
        }
        for d in &mut to.dials {
            if let Some(i) = g.dials.iter().find(|i| d.node == node && i.key == d.of) {
                if let Some(id) = now(i.node) {
                    (d.node, d.of) = (id, i.of.clone());
                }
            }
        }
        to.remove(&[node], false);
        Some(ids)
    }

    /// Gives one use of a node group a group of its own, so that changes to it
    /// do not show in the others.
    pub fn own_node_group(&mut self, graph: u64, node: u64) -> Option<u64> {
        let g = of(self.graph(graph)?.node(node)?, &self.node_groups)?.clone();
        let copy = g.duplicate(self.free_node_group_name(&g.name));
        let id = copy.id;
        self.node_groups.push(Arc::new(copy));
        self.graph_mut(graph)?.node_mut(node)?.group.as_mut()?.id = id;
        Some(id)
    }

    /// Whether a look or anything in its groups changes by keys.
    pub(crate) fn has_look_keys(&self, look: &Look) -> bool {
        let mut todo = look.used();
        let mut seen = std::collections::HashSet::new();
        if !look.key_frames(&[]).is_empty() {
            return true;
        }
        while let Some(id) = todo.pop() {
            let Some(g) = self.node_group(id).filter(|_| seen.insert(id)) else { continue };
            if !g.key_frames(&[]).is_empty() {
                return true;
            }
            todo.extend(g.used());
        }
        false
    }

    /// A copy of a look with all keys moved in time, those in groups too. Such
    /// groups are copied, for others may use them as they are.
    pub(crate) fn shifted_look(&mut self, look: &Look, name: String, by: i32) -> Look {
        let mut done = HashMap::new();
        self.shifted(look, name, by, &mut done)
    }
    fn shifted(&mut self, look: &Look, name: String, by: i32, done: &mut HashMap<u64, u64>) -> Look {
        let mut own = look.duplicate(name);
        own.shift_keys(by);
        for id in own.used() {
            let Some(g) = self.node_group(id).cloned().filter(|g| self.has_look_keys(g)) else { continue };
            let new = match done.get(&id) {
                Some(new) => *new,
                None => {
                    done.insert(id, id);
                    let name = self.free_node_group_name(&g.name);
                    let copy = self.shifted(&g, name, by, done);
                    done.insert(id, copy.id);
                    self.node_groups.push(Arc::new(copy));
                    done[&id]
                }
            };
            own.nodes.iter_mut().filter_map(|n| n.group.as_mut()).filter(|u| u.id == id).for_each(|u| u.id = new);
        }
        own
    }

    /// Takes over a look from another project with all groups it uses. Groups
    /// that are here already, the same in every way, are used as they are.
    pub fn adopt_look(&mut self, from: &Project, id: u64) -> Option<u64> {
        let l = self.taken_over(from, from.look(id)?, self.free_look_name(&from.look(id)?.name), 0)?;
        let id = l.id;
        self.looks.push(Arc::new(l));
        Some(id)
    }
    /// The same for a node group.
    pub fn adopt_node_group(&mut self, from: &Project, id: u64) -> Option<u64> {
        self.adopt_group(from, id, 0)
    }
    fn adopt_group(&mut self, from: &Project, id: u64, deep: usize) -> Option<u64> {
        let g = from.node_group(id)?;
        let same = |o: &&Arc<Look>| o.name == g.name && plain(o, self, 0) == plain(g, from, 0);
        if let Some(o) = self.node_groups.iter().find(same) {
            return Some(o.id);
        }
        let copy = self.taken_over(from, g, self.free_node_group_name(&g.name), deep)?;
        let id = copy.id;
        self.node_groups.push(Arc::new(copy));
        Some(id)
    }
    fn taken_over(&mut self, from: &Project, look: &Look, name: String, deep: usize) -> Option<Look> {
        if deep > 32 {
            return None;
        }
        let mut l = look.duplicate(name);
        for n in &mut l.nodes {
            if let Some(u) = &mut n.group {
                u.id = self.adopt_group(from, u.id, deep + 1).unwrap_or(0);
            }
            for v in &mut n.values {
                if let Value::Source(Source::Group(id)) = v {
                    // Groups of layers go by their names from one project to
                    // the next.
                    let Some(g) = from.group(*id) else { continue };
                    *id = match self.groups.iter().find(|o| o.name == g.name) {
                        Some(o) => o.id,
                        None => {
                            let own = crate::doc::Group { depth: g.depth, ..crate::doc::Group::new(&g.name, g.tag) };
                            self.groups.push(own);
                            self.groups.last().expect("just added").id
                        }
                    };
                }
            }
        }
        Some(l)
    }
}

/// A look without anything that differs between two that do the same: ids are
/// places in the list or names.
pub(crate) fn plain(look: &Look, p: &Project, deep: usize) -> Look {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let number = |s: &dyn Fn(&mut DefaultHasher)| {
        let mut h = DefaultHasher::new();
        s(&mut h);
        h.finish()
    };
    let mut l = look.clone();
    let at = |id: u64| look.nodes.iter().position(|n| n.id == id).map_or(0, |i| i as u64 + 1);
    l.id = 0;
    for n in &mut l.nodes {
        n.id = at(n.id);
        if let Some(u) = &mut n.group {
            let inner = p.node_group(u.id).filter(|_| deep < 32).map(|g| format!("{:?}", plain(g, p, deep + 1)));
            u.id = number(&|h| inner.hash(h));
        }
        for v in &mut n.values {
            match v {
                Value::Source(Source::Group(id)) => {
                    let name = p.group(*id).map(|g| g.name.clone());
                    *id = number(&|h| name.hash(h));
                }
                Value::Pictures(files) => {
                    let short = |f: &Arc<super::File>| {
                        let mut s = super::File::new(f.name.clone(), Vec::new());
                        s.id = number(&|h| f.bytes.hash(h));
                        Arc::new(s)
                    };
                    *files = files.iter().map(short).collect();
                }
                _ => {}
            }
        }
    }
    for k in &mut l.links {
        *k = Link { from: at(k.from), to: at(k.to), input: k.input };
    }
    l.links.sort_by_key(|k| (k.to, k.input, k.from));
    l.backdrops.iter_mut().for_each(|b| b.id = 0);
    l.dials.iter_mut().for_each(|d| d.node = at(d.node));
    l
}
