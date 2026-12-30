//! Project navigation uses the same checked tree as the map. Only the fold keys
//! and ordering are kept between runs. Typing here never writes a search to disk.
use crate::{Line, app::App, tree::{Kind, Tree, What}};
use std::collections::HashSet;
use std::cmp::Reverse;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Sidebar {
    pub folded: HashSet<u64>,
    pub order: u8,
    #[serde(skip)]
    pub quick: u8,
    #[serde(skip)]
    pub query: String,
}

impl Sidebar {
    pub fn active(&self) -> bool { self.quick != 0 || !self.query.trim().is_empty() }

    pub fn matches(&self, t:&Tree, i:u32) -> bool {
        let Some(entry) = t.summaries.get(i as usize).and_then(Option::as_deref) else { return false };
        if self.quick!=0 && !(self.quick&1!=0 && entry.waiting>0 || self.quick&2!=0 && entry.working>0) {return false}
        let query = self.query.to_lowercase();
        let mut terms: Vec<_>=query.split_whitespace().collect();
        if terms.is_empty() { return true }
        let mut pending=vec![i];
        while let Some(j)=pending.pop() {
            let node=&t.nodes[j as usize];
            if node.hidden {continue}
            if matches!(node.full, Kind::Project|Kind::Chat|Kind::File) {
                let name=node.searchable().to_lowercase();
                terms.retain(|term| !name.contains(*term));
                if terms.is_empty() { return true }
            }
            pending.extend(node.kids.iter().copied().filter(|&k| t.included(k)));
        }
        false
    }

    pub fn projects(&self,t:&Tree,area:u32)->Vec<u32> {
        let mut projects=vec![];
        for &i in &t.nodes[area as usize].kids {
            let n=&t.nodes[i as usize];
            if n.hidden {continue}
            if n.what==What::Project { projects.push(i) }
            if n.what==What::List {projects.extend(n.kids.iter().copied().filter(|&k|t.nodes[k as usize].what==What::Project))}
        }
        projects.retain(|&i| self.matches(t,i));
        projects.sort_by_cached_key(|&i| {
            let n=&t.nodes[i as usize];
            let s=t.summaries[i as usize].as_deref().unwrap();
            let rank=match self.order {
                1=>(0,0,0),
                2=>(0,0,n.time),
                3=>(s.helpers,0,0),
                _=>(s.waiting,s.working,n.time)
            };
            (Reverse(rank),n.title().to_lowercase())
        });
        projects
    }
}

impl App {
    pub(crate) fn side_groups(&self) -> Vec<u32> {
        let t=&self.tree;
        if t.nodes.is_empty() || self.steer.laptop && t.root==0 {return vec![]}
        if self.steer.laptop {vec![t.root]} else {
            t.nodes[t.root as usize].kids.iter().copied()
                .filter(|&k| !t.on_laptop(k) && crate::depth::allowed(t,k)).collect()
        }
    }

    pub fn side(&self) -> Vec<Line> {
        let t=&self.tree;
        if t.nodes.is_empty() || self.steer.laptop && t.root==0 {return vec![]}
        let path=self.picked.map(|i|t.path_up(i)).unwrap_or_default();
        let home=path.into_iter().find(|&p|matches!(t.nodes[p as usize].full,Kind::Project|Kind::Area));
        let nav=&self.steer.sidebar;
        let areas=self.side_groups();
        let mut rows=vec![];
        for a in areas {
            let group=&t.nodes[a as usize];
            if group.hidden {continue}
            let projects=nav.projects(t,a);
            if projects.is_empty() && nav.active() {continue}
            let folded=nav.folded.contains(&group.key);
            rows.push(Line { n:a as i32, name:group.name.as_str().into(), area:true, on:Some(a)==home || folded && home.is_some_and(|i| projects.contains(&i)),
                folded, busy:projects.len() as i32, ..Default::default() });
            if folded { continue }
            for i in projects {
                let n=&t.nodes[i as usize];
                let f=t.summaries[i as usize].as_deref().unwrap();
                let [r,g,b]=crate::look::lch(if self.light {0.43} else {0.8},0.1,n.hue);
                let wait=f.waiting>0;
                let count=if wait {f.waiting} else if f.failed>0 {f.failed} else {f.working};
                let text=if nav.order==3 { f.helpers.to_string() } else if count>0 {count.to_string()}
                    else if !n.when.is_empty(){n.when.clone()} else { f.helpers.to_string() };
                rows.push(Line { n:i as i32,name:n.title().into(),on:Some(i)==home, busy:count as i32,
                    dot:if wait {2} else if f.failed>0 {3} else if f.working>0 {1} else {0},
                    tint:slint::Color::from_rgb_u8(r,g,b),meta:text.into(),logo:crate::library::map_logo(n),
                    ..Default::default() });
            }
        }
        rows
    }

    /// The box at the side empties when a word in it is in a name that has just turned private, as the search does. So do
    /// the places Back and Forward go to, or they'd bring the name up again.
    pub(crate) fn forget_private(&mut self, next: &Tree, pending: Option<&mut crate::app::Unheld>) {
        let s = &mut self.steer;
        let places = s.back.iter_mut().chain(&mut s.ahead)
            .chain(s.library_back.as_mut().map(|b| &mut b.1))
            .chain(pending.map(|u| &mut u.place));
        let mut filters = vec![&mut s.sidebar.query];
        let mut searches = vec![];
        for p in places {
            if !p.sidebar.query.is_empty() { filters.push(&mut p.sidebar.query) }
            if !p.typed.is_empty() { searches.push((&mut p.typed, &mut p.hit)) }
        }
        filters.retain(|q| !q.trim().is_empty());
        if filters.is_empty() && searches.is_empty() { return }
        let (t, allowed) = (&self.tree, crate::depth::allowed);
        // A record can be gone because what it was in turned private, or because T3's couldn't be read.
        let gone = |i: u32| t.path_up(i).into_iter().find_map(|j| next.find(t.nodes[j as usize].key)).is_some_and(|j| !allowed(next, j))
            || next.find(t.nodes[i as usize].key).is_none() && self.trust.no_records && matches!(t.nodes[i as usize].what, What::Chat | What::Helper | What::Session | What::Far | What::File | What::Picture);
        // Use the previous text: the new private row no longer carries its aliases.
        for (i, n) in t.nodes.iter().enumerate() {
            if filters.is_empty() && n.link.is_none() { continue }
            if !allowed(t, i as u32) || !gone(i as u32) { continue }
            let name = n.searchable().to_lowercase();
            for q in &mut filters {
                if q.to_lowercase().split_whitespace().any(|w| name.contains(w)) { q.clear() }
            }
            if n.link.is_some() {
                for (q, hit) in &mut searches {
                    if crate::find::Finder::matched_project(&name, q) { q.clear(); **hit = None }
                }
            }
        }
    }

    pub fn sidebar_changed(&mut self) {
        self.over_card = None;
        self.grown+=1;
        if self.tree.overview {
            self.tree.sidebar=self.steer.sidebar.clone();
            self.lay();
            self.changed+=1;
            self.follow();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth;
    use crate::tree::{NONE,State};
    #[test]
    fn several_words_can_match_the_project_and_its_file_but_never_private_names() {
        let mut t=Tree::default();
        let r=t.add(NONE,"pc",What::Pc,Kind::Pc,"PC".into(),0.);
        let a=t.add(r,"a",What::Area,Kind::Area,"Building".into(),0.);
        let p=t.add(a,"p",What::Project,Kind::Project,"Harbor".into(),0.);
        let q=t.add(a,"q",What::Project,Kind::Project,"Atlas".into(),0.);
        let c=t.add(p,"c",What::Chat,Kind::Chat,"Build the inbox".into(),0.);
        t.add(c,"f",What::File,Kind::File,"notes.md".into(),0.);
        t.nodes[c as usize].state=State::Waiting;
        t.nodes[q as usize].time=6;
        t.summaries=depth::summaries(&t);
        let mut nav=Sidebar::default();
        assert_eq!(nav.projects(&t,a),[p,q]);
        for order in [1,2] {nav.order=order; assert_eq!(nav.projects(&t,a),[q,p]);}
        nav.order=3;assert_eq!(nav.projects(&t,a),[p,q]);
        nav.quick=2;assert!(nav.projects(&t,a).is_empty());
        nav.quick=3;nav.query="NOTES har".into();
        assert_eq!(nav.projects(&t,a),[p]);
        t.nodes[c as usize].hidden=true;
        assert!(nav.projects(&t,a).is_empty());
        nav.folded.insert(t.nodes[a as usize].key);
        let restored:Sidebar=serde_json::from_slice(&serde_json::to_vec(&nav).unwrap()).unwrap();
        assert_eq!(restored.folded,nav.folded);
        assert!(!restored.active());
        assert_eq!(restored.order,3);
    }
}
