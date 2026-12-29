use debil_core::event::Item;
use debil_core::session::{Change, Head, Update, add};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

// Numbers only mean something within one `epoch`, the life of the process that gives them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub epoch: String,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub epoch: String,
    pub from: u64,
    pub to: u64,
    pub update: Update,
}

impl Step {
    // A step over several numbers has whole items, so it also fits a copy that is already on its way.
    pub fn fits(&self, place: &Place) -> bool {
        let between = (self.from..self.to).contains(&place.number);
        self.update.all || (self.epoch == place.epoch && between)
    }

    pub fn is_old(&self, place: &Place) -> bool {
        self.epoch == place.epoch && self.to <= place.number
    }

    pub fn end(&self) -> Place {
        Place {
            epoch: self.epoch.clone(),
            number: self.to,
        }
    }
}

pub struct Copy {
    epoch: String,
    pub number: u64,
    began: u64,
    pub head: Option<Box<Head>>,
    head_at: u64,
    pub items: Vec<(Item, u64)>,
}

impl Copy {
    pub fn new(epoch: &str) -> Self {
        Self {
            epoch: epoch.into(),
            number: 0,
            began: 0,
            head: None,
            head_at: 0,
            items: vec![],
        }
    }

    pub fn saved(epoch: &str, head: Box<Head>, items: Vec<Item>) -> Self {
        Self {
            number: 1,
            began: 1,
            head: Some(head),
            head_at: 1,
            items: items.into_iter().map(|item| (item, 1)).collect(),
            ..Self::new(epoch)
        }
    }

    pub fn apply(&mut self, update: Update) -> Option<Step> {
        let (from, to) = (self.number, self.number + 1);
        let known = if update.all { 0 } else { self.items.len() };
        let mut count = known;
        for (index, change) in &update.items {
            match change {
                Change::Whole(_) if *index == count => count += 1,
                _ if *index < count => {}
                _ => return None,
            }
        }
        if update.all {
            self.items.clear();
            self.began = to;
        }
        if let Some(head) = &update.head {
            self.head = Some(head.clone());
            self.head_at = to;
        }
        for (index, change) in &update.items {
            match change {
                Change::Whole(item) if *index == self.items.len() => {
                    self.items.push(((**item).clone(), to))
                }
                Change::Whole(item) => self.items[*index] = ((**item).clone(), to),
                Change::More { text, updated } => {
                    let (item, at) = &mut self.items[*index];
                    item.updated = *updated;
                    add(&mut item.body, text);
                    *at = to;
                }
            }
        }
        self.number = to;
        Some(Step {
            epoch: self.epoch.clone(),
            from,
            to,
            update,
        })
    }

    pub fn since(&self, session: &str, place: &Place) -> Option<Step> {
        let known = place.epoch == self.epoch && (self.began..=self.number).contains(&place.number);
        let from = if known { place.number } else { 0 };
        if known && from == self.number {
            return None;
        }
        let new = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, (_, at))| !known || *at > from);
        let items = new.map(|(index, (item, _))| (index, Change::Whole(Box::new(item.clone()))));
        Some(Step {
            epoch: self.epoch.clone(),
            from,
            to: self.number,
            update: Update {
                session: session.into(),
                head: self.head.clone().filter(|_| !known || self.head_at > from),
                items: items.collect(),
                all: !known,
            },
        })
    }
}

#[derive(Default)]
pub struct Follower(pub HashMap<String, Place>);

impl Follower {
    pub fn next(
        &mut self,
        step: &Arc<Step>,
        copy: impl FnOnce() -> Option<Step>,
    ) -> Option<Arc<Step>> {
        let place = self.0.get_mut(&step.update.session)?;
        if step.is_old(place) {
            return None;
        }
        let step = if step.fits(place) {
            step.clone()
        } else {
            Arc::new(copy()?)
        };
        *place = step.end();
        Some(step)
    }

    pub fn catch_up(&mut self, session: &str, copy: &Copy) -> Option<Step> {
        let place = self.0.entry(session.into()).or_default();
        let step = copy.since(session, place)?;
        *place = step.end();
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debil_core::event::Body;

    fn text(item: &Item) -> &str {
        match &item.body {
            Body::Assistant { text } => text,
            _ => "",
        }
    }

    fn whole(index: usize, text: &str) -> (usize, Change) {
        let body = Body::Assistant { text: text.into() };
        (
            index,
            Change::Whole(Box::new(Item::new(format!("i{index}"), None, body))),
        )
    }

    fn more(index: usize, text: &str) -> (usize, Change) {
        (
            index,
            Change::More {
                text: text.into(),
                updated: 1,
            },
        )
    }

    fn update(items: Vec<(usize, Change)>, all: bool) -> Update {
        Update {
            session: "s".into(),
            head: None,
            items,
            all,
        }
    }

    fn follow(copy: &mut Copy, place: &mut Place, step: Step) {
        assert!(step.fits(place), "{place:?} {step:?}");
        *place = step.end();
        copy.apply(step.update).unwrap();
    }

    #[test]
    fn a_copy_that_was_away_at_any_time_ends_up_the_same() {
        let changes = [
            update(vec![whole(0, "a")], false),
            update(vec![more(0, "b"), whole(1, "x")], false),
            update(vec![more(1, "y"), more(0, "c")], false),
            update(vec![whole(0, "new")], true),
            update(vec![more(0, "er"), whole(1, "z")], false),
        ];
        for lost in 0..1 << changes.len() {
            let mut original = Copy::new("one");
            let (mut copy, mut place) = (Copy::new("mine"), Place::default());
            for (n, change) in changes.iter().enumerate() {
                let step = original.apply(change.clone()).unwrap();
                if lost & (1 << n) != 0 {
                    continue;
                }
                let step = match step.fits(&place) {
                    true => step,
                    false => original.since("s", &place).unwrap(),
                };
                follow(&mut copy, &mut place, step);
            }
            if let Some(step) = original.since("s", &place) {
                follow(&mut copy, &mut place, step);
            }
            let texts = |c: &Copy| {
                c.items
                    .iter()
                    .map(|(i, _)| text(i).to_owned())
                    .collect::<Vec<_>>()
            };
            assert_eq!(texts(&copy), ["newer", "z"], "without {lost:b}");
            assert_eq!(original.since("s", &place), None);
        }
    }

    #[test]
    fn a_step_over_several_numbers_fits_a_copy_in_between() {
        let mut original = Copy::new("one");
        let asked = Place {
            epoch: "one".into(),
            number: 0,
        };
        let (mut copy, mut place) = (Copy::new("mine"), asked.clone());
        for change in [whole(0, "a"), more(0, "b")] {
            let step = original.apply(update(vec![change], false)).unwrap();
            follow(&mut copy, &mut place, step);
        }
        original.apply(update(vec![more(0, "c")], false)).unwrap();
        follow(&mut copy, &mut place, original.since("s", &asked).unwrap());
        assert_eq!(text(&copy.items[0].0), "abc");
        assert_eq!(place.number, 3);
    }

    #[test]
    fn numbers_of_another_life_mean_nothing() {
        let mut original = Copy::new("two");
        original.apply(update(vec![whole(0, "a")], false)).unwrap();
        let place = Place {
            epoch: "one".into(),
            number: 1,
        };
        assert!(original.since("s", &place).unwrap().update.all);
        let ahead = Place {
            epoch: "two".into(),
            number: 9,
        };
        assert!(original.since("s", &ahead).unwrap().update.all);
    }

    #[test]
    fn a_change_with_a_gap_before_it_is_refused() {
        let mut copy = Copy::new("one");
        assert!(copy.apply(update(vec![more(0, "a")], false)).is_none());
        assert!(copy.apply(update(vec![whole(1, "a")], false)).is_none());
        assert_eq!(copy.number, 0);
    }
}
