use crate::hub::{Hub, Want};
use crate::ui::quiet;
use crate::words::t;
use debil_core::event::Body;
use debil_core::server::{Ask, Do};
use gpui_kit::component::button::Button;
use gpui_kit::*;
use pairbench::wire::What;

pub fn open(hub: &Entity<Hub>, of: String, cx: &mut App) {
    hub.update(cx, |hub, cx| {
        if hub.current.as_ref() != Some(&of) {
            hub.open(Some(of.clone()), cx);
        }
        let own = hub
            .rows
            .values()
            .filter(|row| row.beside.as_ref() == Some(&of));
        if let Some(old) = own.max_by_key(|row| row.updated).map(|row| row.id.clone()) {
            return hub.open_beside(Some(old), cx);
        }
        let Some(worker) = hub.rows.get(&of).map(|row| row.worker.clone()) else {
            return;
        };
        let what = What::Ask(Ask::To(of.clone(), Do::SideChat));
        let shown = move |hub: &mut Hub, id: String, cx: &mut Context<Hub>| {
            if hub.current.as_ref() == Some(&of) {
                hub.open_beside(Some(id), cx);
            }
        };
        hub.then(&worker, what, shown, cx);
    });
}

pub fn bring_back(hub: &Entity<Hub>, side: &str, cx: &App) -> Option<Button> {
    let state = hub.read(cx);
    let born = state.head(side)?.meta.created * 1000;
    let items = state.items(side).iter().rev();
    let text = items
        .filter(|(item, _)| item.parent.is_none() && item.started >= born)
        .find_map(|(item, _)| match &item.body {
            Body::Assistant { text } => Some(text.clone()),
            _ => None,
        })?;
    let hub = hub.clone();
    let button = quiet("bring-back", cx)
        .label(t("В основной разговор"))
        .tooltip(t(
            "Добавить последний ответ в поле сообщения основной сессии",
        ));
    Some(button.on_click(move |_, _, cx| {
        hub.update(cx, |hub, cx| hub.want(Want::Insert(text.clone()), cx))
    }))
}
