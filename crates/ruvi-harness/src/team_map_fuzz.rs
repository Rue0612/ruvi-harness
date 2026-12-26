//! THROWAWAY: random histories of teams and goals, checked and dumped.
use super::tests::{agents, draw, goal, task};
use super::*;
use crate::team_list::Teams;
use std::io::Write;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 11).unwrap() % n
    }
}
fn free(taken: &BTreeSet<u32>) -> u32 { (1..).find(|n| !taken.contains(n)).unwrap() }

#[derive(Clone)]
struct G { id: usize, areas: Vec<(usize, u32)>, place: Option<u32>, tasks: usize, draft: bool }
#[derive(Clone, Default)]
struct World { areas: Vec<(usize, u32)>, goals: Vec<G>, lone: Vec<usize>, next: usize }
impl World {
    fn add_team(&mut self) {
        let taken = self.areas.iter().map(|a| a.1).collect();
        self.areas.push((self.next, free(&taken))); self.next += 1;
    }
    fn used(&self, picks: &[usize], but: usize) -> Vec<(usize, u32)> {
        picks.iter().map(|&a| {
            let t = self.goals.iter().filter(|g| g.id != but).flat_map(|g| &g.areas).filter(|x| x.0 == a).map(|x| x.1).collect();
            (a, free(&t))
        }).collect()
    }
    fn outer(&self) -> u32 {
        let mut t: BTreeSet<u32> = self.areas.iter().map(|a| a.1).collect();
        t.extend(self.goals.iter().filter_map(|g| g.place));
        free(&t)
    }
    fn picks(&self, r: &mut Rng, n: usize) -> Vec<usize> {
        let mut out = Vec::new();
        while out.len() < n.min(self.areas.len()) {
            let a = self.areas[r.below(self.areas.len())].0;
            if !out.contains(&a) { out.push(a); }
        }
        out
    }
    fn add_goal(&mut self, r: &mut Rng, n: usize) {
        let p = self.picks(r, n);
        let areas = self.used(&p, usize::MAX);
        let place = (areas.len() != 1).then(|| self.outer());
        let draft = r.below(4) == 0;
        self.goals.push(G { id: self.next, areas, place, tasks: 1 + r.below(6), draft }); self.next += 1;
    }
    fn teams(&self) -> Teams {
        let areas: Vec<_> = self.areas.iter().map(|(id, p)| json!({"repoRoot": "/p/ruvi", "id": format!("t{id}"), "name": format!("Team {id}"), "paths": ["src"], "place": p})).collect();
        let goals: Vec<_> = self.goals.iter().map(|g| {
            let ids: Vec<_> = g.areas.iter().map(|(a, p)| (format!("t{a}"), *p)).collect();
            let used: Vec<_> = ids.iter().map(|(a, p)| (a.as_str(), *p)).collect();
            let tasks = (0..g.tasks.max(used.len())).map(|n| task(&format!("k{}-{n}", g.id), if g.draft {"draft"} else {"working"}, (!used.is_empty()).then(|| used[n % used.len()].0), json!({"agent": format!("c{}-{n}", g.id)}))).collect();
            let mut v = goal(&format!("Goal {}", g.id), if g.draft {"draft"} else {"running"}, &used, tasks);
            v["place"] = json!(g.place);
            if g.draft { v["by"] = json!("x"); v["hash"] = json!("h"); v["pageHash"] = json!("p"); }
            v
        }).collect();
        serde_json::from_value(json!({"areas": areas, "goals": goals})).unwrap()
    }
}
fn places_of(cards: &Cards) -> BTreeMap<String, Slot> {
    cards.nodes.iter().map(|n| {
        let p = &n["card"]["place"]; let i = |v: &Value| i16::try_from(v.as_i64().unwrap()).unwrap();
        (format!("{}|{}|{}", n["card"]["map"].as_str().unwrap_or(""), n["id"].as_str().unwrap(), n["title"].as_str().unwrap()), (i(&p["column"]), i(&p["row"])))
    }).collect()
}

#[test]
fn fuzz() {
    let mut out = std::env::var("FUZZ_OUT").ok().map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap()));
    let mut bad: BTreeMap<&str, (usize, String)> = BTreeMap::new();
    let mut note = |k: &'static str, what: String| { let e = bad.entry(k).or_insert((0, what)); e.0 += 1; };
    let (mut shots, mut restarts) = (0, 0);
    let part: u64 = std::env::var("PART").map_or(9, |p| p.parse().unwrap());
    for seed in 1..=700_u64 {
        if part < 4 && seed / 4 % 4 != part { continue; }
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..20 { r.below(2); }
        let size = [3, 5, 8, 14][usize::try_from(seed % 4).unwrap()];
        let mut w = World::default();
        for _ in 0..size { w.add_team(); }
        let mut places = Places::default();
        let mut before: BTreeMap<String, Slot> = BTreeMap::new();
        let mut home: HashMap<String, Slot> = HashMap::new();
        for step in 0..24 {
            let what = match r.below(12) {
                0..=2 => { let n = 1; w.add_goal(&mut r, n); "goal of one" }
                3..=5 => { w.add_goal(&mut r, 2); "goal of two" }
                6 => { let n = [0, 3, 4][r.below(3)]; w.add_goal(&mut r, n); "goal of 0/3/4" }
                7 | 8 if !w.goals.is_empty() => { let at = r.below(w.goals.len()); w.goals.remove(at); "goal leaves" }
                9 => { let n = w.next; w.next += 1; if w.lone.len() < 4 { w.lone.push(n); } else { w.lone.remove(0); } "lone agent" }
                10 if w.areas.len() < 16 => { w.add_team(); "new team" }
                11 => {
                    // A draft whose teams change.
                    if let Some(at) = w.goals.iter().position(|g| g.draft && g.areas.len() > 1) {
                        let n = 2 + r.below(2); let p = w.picks(&mut r, n); let areas = w.used(&p, w.goals[at].id);
                        w.goals[at].areas = areas;
                    }
                    "draft changes teams"
                }
                _ => "nothing",
            };
            let ids: Vec<String> = w.lone.iter().map(|n| format!("lone{n}")).collect();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            let teams = w.teams();
            let cards = draw(&teams, &agents(&ids), &mut places);
            let now = places_of(&cards);
            let at = format!("seed {seed} step {step} ({what})");
            for (id, s) in &now {
                if before.get(id).is_some_and(|b| b != s) { note("a card moved", format!("{at}: {id} {:?} -> {s:?}", before[id])); }
                if id.starts_with("|t") {
                    let h = *home.entry(id.clone()).or_insert(*s);
                    if h != *s { note("a team came back elsewhere", format!("{at}: {id} {h:?} -> {s:?}")); }
                }
            }
            let mut seen = BTreeSet::new();
            for (id, s) in &now { if !seen.insert((id.split('|').next().unwrap(), *s)) { note("two cards in one place", format!("{at}: {id} {s:?}")); } }
            if cards.nodes.len() >= 512 || cards.edges.len() > 1024 { note("more than Ruvi takes", format!("{at}: {} cards {} edges", cards.nodes.len(), cards.edges.len())); }
            // The plugin starts again with the same work.
            let mut fresh = Places::default();
            let again = places_of(&draw(&teams, &agents(&ids), &mut fresh));
            restarts += 1;
            if let Some((id, s)) = now.iter().find(|(id, s)| id.starts_with('|') && again.get(*id).is_some_and(|a| a != *s)) { note("a restart of ruvi moves a card", format!("{at}: {id} {s:?} -> {:?}", again[id])); }
            // Where the goals of several teams are.
            for area in &w.areas { let id = now.iter().find(|(id, _)| id.starts_with("|t") && id.ends_with(&format!("|Team {}", area.0))); if let Some((_, s)) = id && *s != slot(area.1) { note("a team is not in the place the daemon gave", format!("{at}: Team {} {s:?} not {:?}", area.0, slot(area.1))); } }
            before = now;
            if step % 6 == 5 && let Some(out) = &mut out {
                let mut nodes = cards.nodes.clone();
                for n in &mut nodes { n["actions"] = json!([]); }
                shots += 1;
                writeln!(out, "{}", json!({"seed": seed, "step": step, "teams": w.areas.len(), "nodes": nodes, "edges": cards.edges})).unwrap();
            }
        }
    }
    println!("{shots} maps dumped, {restarts} drawn");
    for (k, (n, first)) in bad { println!("FAIL {k}: {n} times, first {first}"); }
}

fn scene(out: &mut impl Write, name: &str, w: &World, lone: &[&str], places: &mut Places, names: &[(usize, &str)]) {
    let mut teams = w.teams();
    for (id, n) in names { for a in &mut teams.areas { if a.id == format!("t{id}") { a.name = (*n).to_owned(); } } }
    let cards = draw(&teams, &agents(lone), places);
    let mut nodes = cards.nodes.clone();
    for n in &mut nodes { n["actions"] = json!([]); }
    writeln!(out, "{}", json!({"seed": name, "step": 0, "teams": w.areas.len(), "nodes": nodes, "edges": cards.edges})).unwrap();
}
/// Teams 0.. are in the places 1..; `goals` name their teams.
fn world(teams: usize, goals: &[&[usize]]) -> World {
    let mut w = World::default();
    for _ in 0..teams { w.add_team(); }
    w.next = 100;
    for g in goals { let areas = w.used(g, usize::MAX); let place = (areas.len() != 1).then(|| w.outer());
        w.goals.push(G { id: w.next, areas, place, tasks: 3, draft: false }); w.next += 1; }
    w
}
#[test]
fn scenes() {
    let mut out = std::fs::File::create("/tmp/scenes2.jsonl").unwrap();
    for n in 2..=12 { for a in 0..n { for b in a + 1..n { for busy in [false, true] {
        let own: Vec<[usize; 1]> = (0..n).filter(|t| busy || *t == a || *t == b).map(|t| [t]).collect();
        let pair = [a, b];
        let goals: Vec<&[usize]> = own.iter().map(|o| &o[..]).chain([&pair[..]]).collect();
        scene(&mut out, &format!("pair-{n}-{a}-{b}-{busy}"), &world(n, &goals), &[], &mut Places::default(), &[]);
    } } } }
    let mut one = |name: &str, w: &World, lone: &[&str]| scene(&mut out, name, w, lone, &mut Places::default(), &[]);
    one("opposite", &world(4, &[&[0, 2]]), &[]);
    one("opposite-side", &world(4, &[&[1, 3]]), &[]);
    one("opposite-busy", &world(4, &[&[0, 2], &[1], &[3]]), &[]);
    one("three", &world(4, &[&[0, 1, 2]]), &[]);
    one("four", &world(4, &[&[0, 1, 2, 3]]), &[]);
    one("same-two", &world(4, &[&[0, 1], &[0, 1], &[0, 1]]), &[]);
    one("ring", &world(4, &[&[0, 1], &[1, 2], &[2, 3], &[3, 0]]), &[]);
    one("ring-and-cross", &world(4, &[&[0, 1], &[1, 2], &[2, 3], &[3, 0], &[0, 2]]), &[]);
    one("six-idle", &world(6, &[&[0, 1]]), &[]);
    one("nine-idle", &world(9, &[&[0, 1]]), &[]);
    one("eight-busy", &world(8, &[&[0], &[1], &[2], &[3], &[4], &[5], &[6], &[7], &[0, 1], &[4, 7]]), &["a", "b"]);
    one("many", &world(12, &[&[0], &[1], &[2, 3], &[4, 8], &[5], &[6], &[7, 9], &[10, 11], &[0, 1], &[1, 2, 6]]), &["a", "b"]);
}
/// A new goal pushes away a team that stands beyond another goal.
#[test]
fn moved_inside_a_team() {
    let mut places = Places::default();
    let mut w = world(4, &[&[0, 1]]);
    for step in 0..9 {
        let cards = draw(&w.teams(), &[], &mut places);
        let at: Vec<_> = places_of(&cards).into_iter().filter(|(id, _)| id.starts_with('T')).map(|(id, s)| format!("{} {s:?}", id.rsplit('|').next().unwrap())).collect();
        println!("STEP {step}: {}", at.join(", "));
        let areas = w.used(&[0], usize::MAX);
        w.goals.push(G { id: 200 + step, areas, place: None, tasks: 1, draft: false });
    }
}
