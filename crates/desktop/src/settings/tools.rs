use super::secrets::{Listed, Listing};
use super::{line, list, secret_form, tool_form};
use crate::hub::Hub;
use crate::ui::{self, muted, visible};
use crate::words::{fill, t};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::BTreeMap;

pub struct Tools {
    listing: Listing,
}

impl Listed for Tools {
    fn listing(&mut self) -> &mut Listing {
        &mut self.listing
    }

    fn edit(
        &mut self,
        kind: &'static str,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form(kind, Some(name), window, cx);
    }
}

fn about(url: &str, values: &BTreeMap<String, String>) -> String {
    let mut used: Vec<&str> = Vec::new();
    for value in values.values() {
        for part in value.split("${secret:").skip(1) {
            if let Some((name, _)) = part.split_once('}')
                && !used.contains(&name)
            {
                used.push(name);
            }
        }
    }
    let mut text = if url.is_empty() {
        t("Команда на хосте").to_owned()
    } else {
        let parsed = reqwest::Url::parse(url).ok();
        let host = parsed.and_then(|url| {
            let port = url.port().map_or(String::new(), |port| format!(":{port}"));
            Some(format!("{}{port}", url.host_str()?))
        });
        fill(
            "Через хост, {0}",
            &[&host.unwrap_or_else(|| url.to_owned())],
        )
    };
    if !used.is_empty() {
        text = format!("{text}, {}", fill("секрет {0}", &[&used.join(", ")]));
    }
    text
}

impl Tools {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let mut tools = Self {
            listing: Listing::new(hub),
        };
        Listing::load(&mut tools, cx);
        tools
    }

    fn form(
        &mut self,
        kind: &'static str,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.listing.vault.clone() else {
            return;
        };
        let form = tool_form::show(
            kind,
            name,
            None,
            vault,
            self.listing.hub.clone(),
            window,
            cx,
        );
        cx.observe_release(&form, |this, _, cx| Listing::load(this, cx))
            .detach();
    }

    fn row(
        &self,
        kind: &'static str,
        name: &str,
        about: String,
        projects: String,
        cx: &Context<Self>,
    ) -> Div {
        let about = format!("{about}. {projects}");
        line()
            .flex_nowrap()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
                    .child(muted(visible(&about), cx)),
            )
            .child(self.listing.actions(kind, name, cx))
    }
}

impl Render for Tools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listing = &self.listing;
        let head = h_flex().justify_end().child(
            ui::solid("add-tool", t("Добавить"))
                .disabled(listing.vault.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.form("tool", None, window, cx))),
        );
        let body = v_flex()
            .gap(px(14.))
            .child(head)
            .children((!listing.error.is_empty()).then(|| ui::problem(listing.error.clone(), cx)));
        let Some(vault) = listing.vault.clone() else {
            return body.children(listing.error.is_empty().then(|| muted(t("Загрузка…"), cx)));
        };
        let tools: Vec<_> = vault
            .tools
            .iter()
            .map(|(name, tool)| {
                let values = if tool.url.is_empty() {
                    &tool.env
                } else {
                    &tool.headers
                };
                let projects = match tool.unassigned {
                    true => t("Ни в одном проекте").to_owned(),
                    false => secret_form::in_projects(&tool.projects),
                };
                self.row("tool", name, about(&tool.url, values), projects, cx)
            })
            .collect();
        let skills: Vec<_> = vault
            .skills
            .iter()
            .map(|(name, skill)| {
                let about = skill
                    .about
                    .strip_suffix('.')
                    .unwrap_or(&skill.about)
                    .to_owned();
                let projects = secret_form::in_projects(&skill.projects);
                self.row("skill", name, about, projects, cx)
            })
            .collect();
        let tools = match tools.is_empty() {
            true => muted(t("Серверов пока нет."), cx),
            false => list(tools, cx),
        };
        let skills = match skills.is_empty() {
            true => muted(t("Скиллов пока нет."), cx),
            false => list(skills, cx),
        };
        body.child(ui::title(t("MCP-серверы")))
            .child(tools)
            .child(ui::title(t("Скиллы")))
            .child(skills)
    }
}
