//! Animation style, speed, preview, reduced motion and diagnostics.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;

use glaze_common::config::MotionStyle;

use crate::catalog::Page;
use crate::store::Doc;
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::{duration_scale, reduced_motion, App};

/// A paper square that glides across a track with the current timing.
fn demo(app: &App) -> gtk::Box {
    let area = gtk::DrawingArea::new();
    area.set_content_height(56);
    area.set_hexpand(true);
    area.add_css_class("fs-preview-box");
    area.update_property(&[gtk::accessible::Property::Label("Animation preview")]);
    let pos = Rc::new(Cell::new(0.0f64));
    {
        let a = app.clone();
        let pos = pos.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let t = a.tokens();
            let p = &t.palette;
            let set = |c: glaze_design::Color| {
                cr.set_source_rgb(c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0)
            };
            let (w, h) = (w as f64, h as f64);
            set(p.border.over(p.surface, 1.0));
            cr.rectangle(16.0, h / 2.0, w - 32.0, 1.0);
            let _ = cr.fill();
            let s = 30.0;
            let x = 16.0 + (w - 32.0 - s) * pos.get();
            set(p.accent);
            cr.rectangle(x + 2.0, h / 2.0 - s / 2.0 + 2.0, s, s);
            let _ = cr.fill();
            set(p.surface_raised);
            cr.rectangle(x, h / 2.0 - s / 2.0, s, s);
            let _ = cr.fill_preserve();
            set(p.ink);
            cr.set_line_width(t.metrics.stroke_width.max(1.0));
            let _ = cr.stroke();
        });
    }
    let play = gtk::Button::with_label("Play");
    let a = app.clone();
    let ar = area.clone();
    let target = Rc::new(Cell::new(1.0f64));
    play.connect_clicked(move |_| {
        let cfg = a.cfg();
        let from = pos.get();
        let to = target.get();
        target.set(1.0 - to);
        let ms = if reduced_motion(&cfg) {
            0.0
        } else {
            420.0 * duration_scale(&cfg)
        };
        if ms <= 0.0 {
            pos.set(to);
            ar.queue_draw();
            return;
        }
        let t0 = Instant::now();
        let pos = pos.clone();
        ar.add_tick_callback(move |w, _| {
            let t = (t0.elapsed().as_secs_f64() * 1000.0 / ms).min(1.0);
            // Critically damped feel: ease-out cubic, no overshoot.
            let e = 1.0 - (1.0 - t).powi(3);
            pos.set(from + (to - from) * e);
            w.queue_draw();
            if t >= 1.0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    });
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.set_margin_start(16);
    b.set_margin_end(16);
    b.set_margin_top(6);
    b.set_margin_bottom(8);
    b.append(&area);
    b.append(&play);
    play.set_valign(gtk::Align::Center);
    b
}

pub fn build(app: &App) -> gtk::Widget {
    let cfg = app.cfg();
    let page = PageBuilder::new(app, Page::Animation);
    let motion = Card::new(
        "Motion",
        Some("Play the preview to try your animation speed."),
    );
    motion.add(&demo(app));
    let style = widgets::enum_choice(
        app,
        "motion.style",
        Doc::Main,
        "motion.style",
        &[
            (MotionStyle::Smooth, "Smooth"),
            (MotionStyle::Snappy, "Snappy"),
            (MotionStyle::Off, "Off"),
        ],
        if cfg.motion.style == MotionStyle::StopMotion {
            MotionStyle::Smooth
        } else {
            cfg.motion.style
        },
        None,
    );
    motion.add(&style.root);
    // Speed on a log2 scale: -2..2 => 0.25x..4x.
    let (r, s) = widgets::slider(
        app,
        "motion.speed",
        -2.0,
        2.0,
        0.25,
        cfg.motion.speed.log2(),
        None,
        |v| format!("{:.2}×", 2f64.powf(v)),
        |a, v| {
            let speed = (2f64.powf(v) * 100.0).round() / 100.0;
            a.set(
                Doc::Main,
                "motion.speed",
                toml::Value::Float(speed),
                "Animation speed",
            )
        },
    );
    s.add_mark(0.0, gtk::PositionType::Bottom, Some("1×"));
    s.add_mark(-1.0, gtk::PositionType::Bottom, Some("½×"));
    s.add_mark(1.0, gtk::PositionType::Bottom, Some("2×"));
    // Level with the track, not with track and marks together.
    if let Some(value) = s.next_sibling() {
        value.set_valign(gtk::Align::Start);
    }
    motion.add(&r.root);
    let movement = match cfg.motion.intensity.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => 0,
        "low" | "subtle" => 1,
        "high" | "full" => 3,
        _ => 2,
    };
    let (r, _) = widgets::dropdown(
        app,
        "motion.intensity",
        &["None", "Subtle", "Standard", "Pronounced"].map(str::to_string),
        movement,
        None,
        false,
        |a, i| {
            a.set(
                Doc::Main,
                "motion.intensity",
                ["off", "low", "normal", "high"][i].into(),
                "Window movement",
            )
        },
    );
    motion.add(&r.root);
    page.add(&motion.frame);
    let acc = Card::new("Accessibility", None);
    acc.add(
        &widgets::switch(
            app,
            "appearance.reduced_motion",
            Doc::Main,
            "appearance.reduced_motion",
            cfg.appearance.reduced_motion,
            Some("Turn off transitions and movement."),
        )
        .root,
    );
    page.add(&acc.frame);
    let diag = Card::new("Diagnostics", None);
    diag.add(
        &widgets::switch(
            app,
            "motion.log_frame_times",
            Doc::Main,
            "motion.log_frame_times",
            cfg.motion.log_frame_times,
            Some("Record animation timings to help troubleshoot stutter."),
        )
        .root,
    );
    let advanced = widgets::Advanced::new(app, Page::Animation);
    advanced.add(&diag.frame);
    page.add(&advanced.root);
    page.finish()
}
