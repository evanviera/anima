//! Several shots can be selected in the strip, to give all of them the same
//! look, or to move, copy or delete them together.

use crate::app::App;
use crate::nodes::look_list;
use crate::timing::plural;
use anima_core::history::Cursor;
use anima_core::{Project, Shot};
use egui::Ui;
use std::ops::RangeInclusive;
use std::sync::Arc;

#[derive(Default)]
pub struct PickedShots {
    /// The shot that was the current one then. With another one they do not
    /// count any more.
    with: u64,
    shots: Vec<u64>,
}

/// Puts some shots at one of the gaps between all of them, in the order they
/// had.
fn gather(p: &mut Project, list: &[usize], gap: usize) {
    let at = gap - list.iter().filter(|i| **i < gap).count();
    let moved: Vec<Arc<Shot>> = list.iter().map(|i| p.shots[*i].clone()).collect();
    let mut i = 0;
    p.shots.retain(|_| {
        i += 1;
        !list.contains(&(i - 1))
    });
    p.shots.splice(at..at, moved);
}

impl App {
    /// The selected shots, in the order of the strip. The current one is always
    /// there.
    pub fn picked_shots(&self) -> Vec<usize> {
        let (now, p) = (self.shot().id, &self.timeline.shots);
        let picked = |s: &Arc<Shot>| s.id == now || (p.with == now && p.shots.contains(&s.id));
        self.project.shots.iter().enumerate().filter(|(_, s)| picked(s)).map(|(i, _)| i).collect()
    }

    /// The current one has to be among them.
    fn select_shots(&mut self, list: &[usize]) {
        let shots = list.iter().map(|i| self.project.shots[*i].id).collect();
        self.timeline.shots = PickedShots { with: self.shot().id, shots };
    }

    pub fn only_shot(&mut self, i: usize) {
        self.timeline.shots = PickedShots::default();
        self.go_to_shot(i);
    }

    /// Adds a shot to the selection or takes it out. One goes on looking at
    /// the current shot, unless it is this one.
    pub fn toggle_shot(&mut self, i: usize) {
        let mut list = self.picked_shots();
        match list.iter().position(|s| *s == i) {
            None => list.push(i),
            Some(_) if list.len() == 1 => return,
            Some(at) => {
                list.remove(at);
                if i == self.cursor.shot {
                    let next = list.iter().copied().min_by_key(|s| s.abs_diff(i));
                    self.go_to_shot(next.expect("there are others"));
                }
            }
        }
        self.select_shots(&list);
    }

    pub fn pick_shots_up_to(&mut self, i: usize) {
        let now = self.cursor.shot;
        let list: RangeInclusive<usize> = now.min(i)..=now.max(i);
        self.select_shots(&list.collect::<Vec<_>>());
    }

    pub fn pick_all_shots(&mut self) {
        self.select_shots(&(0..self.project.shots.len()).collect::<Vec<_>>());
    }

    /// Drops the dragged shot, and those selected with it, at a gap.
    pub fn move_shots(&mut self, from: usize, gap: usize) {
        let picked = self.picked_shots();
        let list = if picked.contains(&from) { picked } else { vec![from] };
        let mut new = Project::clone(&self.project);
        gather(&mut new, &list, gap);
        if new.shots.iter().map(|s| s.id).eq(self.project.shots.iter().map(|s| s.id)) {
            return;
        }
        self.edit(if list.len() > 1 { "Move shots" } else { "Move shot" }, |p, c| {
            let id = p.shots[c.shot].id;
            gather(p, &list, gap);
            c.shot = p.shots.iter().position(|s| s.id == id).unwrap_or(0);
        });
    }

    /// A shot of one second after this one, with its layers and its background.
    pub fn new_shot(&mut self) {
        let near = self.film.drawn;
        let (name, carried, in_film) = self.edit("New shot", |p, c| {
            let at = c.shot + 1;
            let name = p.name_after(&p.shots[c.shot], at, near);
            let next = p.shots[c.shot].next(c.layer, name, p.second());
            let name = next.shot.name.clone();
            p.shots.insert(at, Arc::new(next.shot));
            *c = Cursor { shot: at, layer: next.layer, frame: 0 };
            (name, next.carried, p.add_to_film(at..at + 1, near))
        });
        self.timeline.reveal_shot = true;
        self.timeline.reveal_layer = true;
        let from = &self.project.shots[self.cursor.shot - 1].name;
        let what = match &carried[..] {
            [] => None,
            [one] => Some(format!("“{one}”")),
            [one, two] => Some(format!("“{one}” and “{two}”")),
            all => Some(plural(all.len(), "layer")),
        };
        if let Some(what) = what {
            self.toast(format!("“{name}” starts with {what} from “{from}”"));
        }
        self.say_if_not_in_film(in_film);
    }

    /// Copies of all of them come after the last one, and are selected then.
    pub fn duplicate_shots(&mut self) {
        let list = self.picked_shots();
        let (n, end) = (list.len(), list[list.len() - 1] + 1);
        let which = list.iter().position(|i| *i == self.cursor.shot).unwrap_or(0);
        let near = self.film.drawn;
        let in_film = self.edit(if n > 1 { "Duplicate shots" } else { "Duplicate shot" }, |p, c| {
            for (i, at) in list.iter().zip(end..) {
                let mut copy = p.shots[*i].duplicate();
                copy.name = p.copy_name_at(&copy.name, at);
                p.shots.insert(at, Arc::new(copy));
            }
            c.shot = end + which;
            p.add_to_film(end..end + n, near)
        });
        self.select_shots(&(end..end + n).collect::<Vec<_>>());
        self.timeline.reveal_shot = true;
        self.say_if_not_in_film(in_film);
    }

    pub fn delete_shots(&mut self) {
        let list = self.picked_shots();
        self.edit(if list.len() > 1 { "Delete shots" } else { "Delete shot" }, |p, c| {
            list.iter().rev().for_each(|i| p.remove_shot(*i));
            *c = Cursor { shot: list[0].min(p.shots.len() - 1), layer: 0, frame: 0 };
        });
        if list.len() > 1 {
            self.toast(format!("Deleted {}", plural(list.len(), "shot")));
        }
    }

    /// Gives shots a look, or takes theirs away.
    pub fn give_look(&mut self, shots: &[usize], look: Option<u64>) {
        let new = |i: &&usize| self.project.shots[**i].look != look;
        let n = shots.iter().filter(new).count();
        if n == 0 {
            return;
        }
        self.edit(if look.is_some() { "Use look" } else { "No look" }, |p, _| {
            shots.iter().for_each(|i| p.shot_mut(*i).look = look);
        });
        self.preview.kept |= look.is_some();
        if shots.len() > 1 {
            let look = self.project.looks.iter().find(|l| Some(l.id) == look);
            let what = look.map_or("have no look now".into(), |l| format!("use “{}” now", l.name));
            self.toast(format!("{} {what}", plural(shots.len(), "shot")));
        }
    }
}

/// The looks to choose from, for the menus of shots.
pub fn look_menu(app: &mut App, ui: &mut Ui, shots: &[usize]) {
    let title = match shots.len() {
        1 => "Look".to_string(),
        n => format!("Look of {n} shots"),
    };
    ui.menu_button(title, |ui| look_list(app, ui, shots));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shots_are_moved_together_and_keep_their_order() {
        let names = |p: &Project| p.shots.iter().map(|s| s.name.as_str()).collect::<String>();
        let with = |list: &[usize], gap: usize| {
            let mut p = Project::new("p", 16, 16, 24.0);
            p.shots = ["a", "b", "c", "d", "e"].map(|n| Arc::new(Shot::new(n))).to_vec();
            gather(&mut p, list, gap);
            names(&p)
        };
        assert_eq!(with(&[0, 2], 5), "bdeac");
        assert_eq!(with(&[1, 4], 0), "beacd");
        assert_eq!(with(&[1, 3], 3), "acbde");
        assert_eq!(with(&[2], 2), "abcde");
        assert_eq!(with(&[2], 3), "abcde");
    }
}
