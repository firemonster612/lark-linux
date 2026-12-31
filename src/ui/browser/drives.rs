//! Drives, the Trash count and templates for the places column, and
//! mounting and ejecting drives.

use gpui::Context;
use lark::ops::Drive;

use crate::browse::pane::Pick;

use super::Browser;

impl Browser {
    pub(in crate::ui) fn load_places(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (drives, trash_count, templates) = cx
                .background_executor()
                .spawn(async move {
                    let count = lark::ops::trash_items().len();
                    (lark::ops::drives(), count, lark::ops::templates())
                })
                .await;
            this.update(cx, |this, cx| {
                this.drives = drives;
                this.trash_count = Some(trash_count);
                this.set_template_files(templates);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(in crate::ui) fn mount(&mut self, drive: Drive, cx: &mut Context<Self>) {
        let id = self.pane_id;
        let generation = self.pane.generation();
        cx.spawn(async move |this, cx| {
            let device = drive.device.clone();
            let result = cx
                .background_executor()
                .spawn(async move { lark::ops::mount(&device) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(dir) => this.navigate_unless_moved(id, generation, dir, cx),
                    Err(e) => this.show_notice(e, true, cx),
                }
                this.load_places(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(in crate::ui) fn eject(&mut self, drive: Drive, cx: &mut Context<Self>) {
        if let Some(mount) = &drive.mount {
            let home = self.favorites[0].path.clone();
            for id in self.pane_ids() {
                self.with_pane(id, |this| {
                    if this.pane.dir.starts_with(mount) {
                        this.navigate(home.clone(), Pick::Nothing, cx);
                    }
                });
            }
        }
        cx.spawn(async move |this, cx| {
            let device = drive.device.clone();
            let result = cx
                .background_executor()
                .spawn(async move { lark::ops::eject(&device) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.show_notice(format!("{} can be removed", drive.name), false, cx),
                    Err(e) => this.show_notice(e, true, cx),
                }
                this.load_places(cx);
            })
            .ok();
        })
        .detach();
    }
}
