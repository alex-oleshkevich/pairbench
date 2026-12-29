use super::secrets::Vault;
use super::{line, tool_form};
use crate::hub::{Hub, when_done};
use crate::ui::{self, folder_name, muted};
use crate::words::{fill, t};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct Pool {
    hub: Entity<Hub>,
    vault: Option<Rc<Vault>>,
    error: String,
    wrong: Option<(PathBuf, String)>,
    count: usize,
}

impl Pool {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let mut pool = Self {
            hub,
            vault: None,
            error: String::new(),
            wrong: None,
            count: 0,
        };
        pool.load(cx);
        pool
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.count += 1;
        let mine = self.count;
        let work = self.hub.read(cx).api.host::<Vault, _>("vault");
        when_done(work, cx, move |this, said, _| match said {
            _ if mine != this.count => {}
            Ok(vault) => {
                this.vault = Some(Rc::new(vault));
                this.error.clear();
            }
            Err(error) => this.error = error.to_string(),
        });
    }

    fn assign(&mut self, name: &str, dir: &Path, on: bool, cx: &mut Context<Self>) {
        self.wrong = None;
        let dir = dir.to_owned();
        let what = json!({ "assign": [name, dir, on] });
        let work = self.hub.read(cx).api.host::<Value, _>(what);
        when_done(work, cx, |this, said, cx| {
            this.wrong = said.err().map(|error| (dir, error.to_string()));
            this.load(cx);
        });
        cx.notify();
    }

    fn add(pool: &Entity<Self>, dir: &Path, window: &mut Window, cx: &mut App) {
        let Self { hub, vault, .. } = pool.read(cx);
        let (hub, Some(vault)) = (hub.clone(), vault.clone()) else {
            return;
        };
        let form = tool_form::show("tool", None, Some(dir.into()), vault, hub, window, cx);
        pool.update(cx, |_, cx| {
            cx.observe_release(&form, |this, _, cx| this.load(cx))
                .detach();
        });
    }
}

pub fn list(pool: &Entity<Pool>, dir: &Path, cx: &App) -> Div {
    let Pool {
        vault,
        error,
        wrong,
        ..
    } = pool.read(cx);
    let wrong = wrong.as_ref().filter(|(own, _)| own == dir);
    let error = wrong.map_or(error, |(_, error)| error);
    let tools = vault.iter().flat_map(|vault| &vault.tools);
    let rows: Vec<_> = tools
        .map(|(name, tool)| {
            let everywhere = !tool.unassigned && tool.projects.is_empty();
            let (pool, dir, own) = (pool.clone(), dir.to_owned(), name.clone());
            h_flex()
                .gap(px(6.))
                .min_h(px(26.))
                .child(
                    Checkbox::new(SharedString::from(format!("server-{name}")))
                        .label(name.clone())
                        .checked(everywhere || tool.projects.contains(&dir))
                        .disabled(everywhere)
                        .on_change(move |on: &bool, _, cx| {
                            pool.update(cx, |pool, cx| pool.assign(&own, &dir, *on, cx))
                        }),
                )
                .children(everywhere.then(|| muted(t("во всех проектах"), cx)))
        })
        .collect();
    let empty = (vault.is_some() && rows.is_empty()).then(|| muted(t("Серверов пока нет."), cx));
    let (own, to) = (pool.clone(), dir.to_owned());
    line()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(200.))
                .child(muted(t("MCP с хоста"), cx))
                .children(rows)
                .children(empty)
                .children((!error.is_empty()).then(|| ui::problem(error.clone(), cx))),
        )
        .child(
            ui::plain("add-server", t("Добавить сервер"))
                .accessibility_label(fill("Добавить MCP-сервер в {0}", &[&folder_name(dir)]))
                .disabled(vault.is_none())
                .on_click(move |_, window, cx| Pool::add(&own, &to, window, cx)),
        )
}
