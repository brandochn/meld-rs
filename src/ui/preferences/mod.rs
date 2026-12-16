#![cfg(feature = "gui")]
//! Full preferences dialog — an Adwaita replica of the original Meld's
//! `preferences.ui` / `preferences.py`.
//!
//! The dialog is an `Adw.PreferencesDialog` with four `Adw.PreferencesPage`s
//! (Editor, Folder Comparison, Version Control, Filters), each holding
//! `Adw.PreferencesGroup`s of rows, mirroring the original layout.
//!
//! Settings are applied in real time: every widget handler mutates the
//! settings, saves them, and fires the change callback — matching the
//! original Meld's live GSettings binding behaviour (no OK/Cancel).

mod column_list;
mod filter_list;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sourceview5 as gsv;
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::config::settings::{MeldSettings, DIFF_COLOR_KEYS, DIFF_COLOR_PRESETS};
use crate::tr;
use crate::utils::color::{extended_palette, parse_hex_rgb, rgb_to_hex, EXTENDED_PALETTE_COLUMNS};

/// Callback invoked every time a setting is modified in the dialog.
/// The dialog saves to disk before calling this, so `apply_settings`
/// can simply read from the shared `RefCell` or reload from disk.
pub type SettingsChangedCallback = Box<dyn Fn()>;

/// Closures invoked when the dialog closes, to flush uncommitted edits.
type FlushSink = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

/// Shared slot holding the Diff Colours group's widget-sync closure,
/// registered once the widgets exist so handlers (created earlier) can
/// request a refresh after updating the settings.
type DiffColorsSyncSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// Full preferences dialog with search and four Adwaita preferences pages.
/// Modeless — settings take effect immediately as the user changes them.
pub struct PreferencesDialog {
    dialog: adw::PreferencesDialog,
    parent: Option<gtk::Window>,
    settings: Rc<RefCell<MeldSettings>>,
}

impl PreferencesDialog {
    /// Create a new preferences dialog.
    ///
    /// `on_changed` is called after every setting modification so that
    /// the caller can apply the new values to open documents.
    /// `parent` is the window used to present the dialog.
    pub fn new(on_changed: SettingsChangedCallback, parent: Option<&gtk::Window>) -> Self {
        let settings = MeldSettings::load().unwrap_or_default();
        let settings_rc = Rc::new(RefCell::new(settings));
        let on_changed_rc = Rc::new(RefCell::new(Some(on_changed)));
        let ctx = Rc::new(SettingsCtx {
            settings: Rc::clone(&settings_rc),
            on_changed: on_changed_rc,
        });

        let dialog = adw::PreferencesDialog::new();
        dialog.set_title(&tr!("Preferences"));
        dialog.set_search_enabled(true);
        dialog.set_width_request(800);

        // Flush callbacks for widgets holding uncommitted text edits
        // (filter name/pattern entries commit on Enter or focus loss).
        let flushes: FlushSink = Rc::new(RefCell::new(Vec::new()));
        // Objects that must stay alive for as long as the dialog does
        // (e.g. ColumnList, whose row handlers hold weak references).
        let keep_alive: Rc<RefCell<Vec<Box<dyn std::any::Any>>>> =
            Rc::new(RefCell::new(Vec::new()));

        dialog.add(&build_editor_page(&ctx));
        dialog.add(&build_folder_page(&ctx, &keep_alive));
        dialog.add(&build_vc_page(&ctx));
        dialog.add(&build_filters_page(&ctx, &flushes));

        // Save on close (belt-and-suspenders — every change already saves).
        let s = Rc::clone(&settings_rc);
        dialog.connect_closed(move |_| {
            for flush in flushes.borrow().iter() {
                flush();
            }
            let _ = s.borrow().save();
            // Release the keep-alive objects now that the dialog is gone.
            keep_alive.borrow_mut().clear();
        });

        Self {
            dialog,
            parent: parent.cloned(),
            settings: settings_rc,
        }
    }

    /// Show the dialog.
    pub fn present(&self) {
        self.dialog.present(self.parent.as_ref());
    }

    /// Returns the shared settings being edited by this dialog.
    pub fn settings(&self) -> &Rc<RefCell<MeldSettings>> {
        &self.settings
    }
}

// ── Shared settings handle ─────────────────────────────────────────

/// Shared handle for persisting + notifying on every setting change.
///
/// Mirrors the original Meld's live GSettings binding behaviour: each widget
/// handler mutates the settings, saves them, and fires the change callback.
struct SettingsCtx {
    settings: Rc<RefCell<MeldSettings>>,
    on_changed: Rc<RefCell<Option<SettingsChangedCallback>>>,
}

impl SettingsCtx {
    /// Apply `f` to the settings, then persist and notify.
    fn update(&self, f: impl FnOnce(&mut MeldSettings)) {
        {
            let mut s = self.settings.borrow_mut();
            f(&mut s);
        }
        self.notify();
    }

    fn notify(&self) {
        let _ = self.settings.borrow().save();
        if let Some(ref cb) = *self.on_changed.borrow() {
            cb();
        }
    }
}

// ── Widget helpers ─────────────────────────────────────────────────

/// Build an `Adw.SwitchRow` that invokes `on_toggle` when the user
/// flips the switch.
fn switch_row(
    title: &str,
    subtitle: Option<&str>,
    active: bool,
    on_toggle: impl Fn(bool) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_title(&tr!(title));
    if let Some(subtitle) = subtitle {
        row.set_subtitle(&tr!(subtitle));
    }
    row.set_active(active);
    row.connect_active_notify(move |row| on_toggle(row.is_active()));
    row
}

/// Build an `Adw.ComboRow` listing `options` as `(id, label)` pairs.
///
/// The model holds the human-readable labels; `on_select` receives the id
/// of the newly selected entry.
fn combo_row(
    title: &str,
    subtitle: Option<&str>,
    options: &[(&'static str, &'static str)],
    selected_id: &str,
    on_select: impl Fn(&str) + 'static,
) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_title(&tr!(title));
    if let Some(subtitle) = subtitle {
        row.set_subtitle(&tr!(subtitle));
    }
    let labels: Vec<String> = options
        .iter()
        .map(|(_, label)| tr!(*label).into_owned())
        .collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let model = gtk::StringList::new(&label_refs);
    row.set_model(Some(&model));
    let ids: Vec<&'static str> = options.iter().map(|(id, _)| *id).collect();
    let selected = options
        .iter()
        .position(|(id, _)| *id == selected_id)
        .unwrap_or(0) as u32;
    row.set_selected(selected);
    row.connect_selected_notify(move |row| {
        let index = row.selected() as usize;
        if let Some(id) = ids.get(index) {
            on_select(id);
        }
    });
    row
}

/// Build an `Adw.ExpanderRow` with an enable switch, keeping its expanded
/// state in sync with the switch (mirrors the original's bidirectional
/// `sync-create` binding) and invoking `on_toggle` on changes.
fn expander_row(
    title: &str,
    subtitle: Option<&str>,
    enabled: bool,
    on_toggle: impl Fn(bool) + 'static,
) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::new();
    row.set_show_enable_switch(true);
    row.set_title(&tr!(title));
    if let Some(subtitle) = subtitle {
        row.set_subtitle(&tr!(subtitle));
    }
    row.set_enable_expansion(enabled);
    row.set_expanded(enabled);
    row.connect_enable_expansion_notify(move |row| {
        let enabled = row.enables_expansion();
        row.set_expanded(enabled);
        on_toggle(enabled);
    });
    row.connect_expanded_notify(|row| {
        row.set_enable_expansion(row.is_expanded());
    });
    row
}

// ── Page builders ──────────────────────────────────────────────────

// GtkFontButton (and its GtkFontChooser interface methods) is deprecated
// since GTK 4.10 in favour of GtkFontDialogButton, but the original Meld
// `preferences.ui` uses it and it remains fully functional.
#[allow(deprecated)]
fn build_editor_page(ctx: &Rc<SettingsCtx>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&tr!("Editor"));
    page.set_icon_name(Some("text-editor-symbolic"));

    // Built first so the Interface Style handler below can re-sync the
    // swatches to the other appearance's palette when it changes; the
    // group itself is added to the page after Appearance.
    let (diff_colors_group, sync_diff_colors) = build_diff_colors_group(ctx);

    // ── Appearance ──
    let appearance = adw::PreferencesGroup::new();
    appearance.set_title(&tr!("Appearance"));

    let style_variant = ctx.settings.borrow().style_variant.clone();
    let c = Rc::clone(ctx);
    let sync_diff_colors = Rc::clone(&sync_diff_colors);
    appearance.add(&combo_row(
        "Interface Style",
        None,
        &[
            ("default", "Follow System"),
            ("force-light", "Light"),
            ("force-dark", "Dark"),
        ],
        &style_variant,
        move |id| {
            // Apply the colour scheme first so the settings callback (which
            // re-applies the GtkSourceView style scheme to open documents)
            // observes the new appearance.
            crate::ui::style::apply_style_variant(id);
            c.update(|s| s.style_variant = id.to_string());
            // The diff colour swatches show the current appearance's
            // palette, so refresh them for the new appearance.
            sync_diff_colors();
        },
    ));

    let custom_font = ctx.settings.borrow().custom_font.clone();
    let use_system_font = ctx.settings.borrow().use_system_font;
    let c = Rc::clone(ctx);
    let font_expander = expander_row(
        "Use Custom Font",
        Some("Choose a font different to the system default monospace font"),
        !use_system_font,
        move |enabled| c.update(|s| s.use_system_font = !enabled),
    );
    let font_row = adw::ActionRow::new();
    font_row.set_title(&tr!("Font"));
    font_row.set_subtitle(&tr!("The font used within the editor"));
    let font_button = gtk::FontButton::new();
    font_button.set_use_font(true);
    font_button.set_font(&custom_font);
    font_button.set_valign(gtk::Align::Center);
    font_row.add_suffix(&font_button);
    font_expander.add_row(&font_row);
    let c = Rc::clone(ctx);
    font_button.connect_font_notify(move |button| {
        if let Some(font) = button.font() {
            c.update(|s| s.custom_font = font.to_string());
        }
    });
    appearance.add(&font_expander);

    let highlight_syntax = ctx.settings.borrow().highlight_syntax;
    let style_scheme = ctx.settings.borrow().style_scheme.clone();
    let c = Rc::clone(ctx);
    let syntax_expander = expander_row(
        "Use Syntax Highlighting",
        None,
        highlight_syntax,
        move |enabled| c.update(|s| s.highlight_syntax = enabled),
    );
    let scheme_row = adw::ActionRow::new();
    scheme_row.set_title(&tr!("Color Scheme"));
    let chooser = gsv::StyleSchemeChooserButton::new();
    chooser.set_valign(gtk::Align::Center);
    chooser.add_css_class("flat");
    let manager = gsv::StyleSchemeManager::default();
    if let Some(scheme) = manager.scheme(&style_scheme) {
        chooser.set_style_scheme(&scheme);
    }
    scheme_row.add_suffix(&chooser);
    syntax_expander.add_row(&scheme_row);
    let c = Rc::clone(ctx);
    chooser.connect_style_scheme_notify(move |chooser| {
        c.update(|s| s.style_scheme = chooser.style_scheme().id().to_string());
    });
    appearance.add(&syntax_expander);

    page.add(&appearance);
    page.add(&diff_colors_group);

    // ── Wrap Text ──
    let wrap_group = adw::PreferencesGroup::new();
    let wrap_mode = ctx.settings.borrow().wrap_mode.clone();
    let c = Rc::clone(ctx);
    wrap_group.add(&combo_row(
        "Wrap Text",
        Some("How text should be wrapped when wider than the pane"),
        &[
            ("none", "Never"),
            ("word", "At Spaces"),
            ("char", "Anywhere"),
        ],
        &wrap_mode,
        move |id| c.update(|s| s.wrap_mode = id.to_string()),
    ));
    page.add(&wrap_group);

    // ── Highlighting toggles ──
    let toggles = adw::PreferencesGroup::new();
    let highlight_current_line = ctx.settings.borrow().highlight_current_line;
    let c = Rc::clone(ctx);
    toggles.add(&switch_row(
        "Highlight Current Line",
        Some("Make the current line stand out with highlights"),
        highlight_current_line,
        move |on| c.update(|s| s.highlight_current_line = on),
    ));
    let show_line_numbers = ctx.settings.borrow().show_line_numbers;
    let c = Rc::clone(ctx);
    toggles.add(&switch_row(
        "Show Line Numbers",
        Some("Display line numbers next to each line of text"),
        show_line_numbers,
        move |on| c.update(|s| s.show_line_numbers = on),
    ));
    page.add(&toggles);

    // ── Show whitespace ──
    let whitespace_group = adw::PreferencesGroup::new();
    let enable_space_drawer = ctx.settings.borrow().enable_space_drawer;
    let c = Rc::clone(ctx);
    whitespace_group.add(&switch_row(
        "Show whitespace",
        None,
        enable_space_drawer,
        move |on| c.update(|s| s.enable_space_drawer = on),
    ));
    page.add(&whitespace_group);

    // ── Indentation ──
    let indentation = adw::PreferencesGroup::new();
    indentation.set_title(&tr!("Indentation"));
    let spaces = ctx.settings.borrow().insert_spaces_instead_of_tabs;
    let tab_id = if spaces { "spaces" } else { "tab" };
    let c = Rc::clone(ctx);
    indentation.add(&combo_row(
        "Tab character",
        Some("The character to be inserted for Tab"),
        &[("tab", "Tab"), ("spaces", "Spaces")],
        tab_id,
        move |id| c.update(|s| s.insert_spaces_instead_of_tabs = id == "spaces"),
    ));
    let indent_width = ctx.settings.borrow().indent_width;
    let c = Rc::clone(ctx);
    let indent_spin = adw::SpinRow::with_range(1.0, 8.0, 1.0);
    indent_spin.set_title(&tr!("Indentation Size"));
    indent_spin.set_subtitle(&tr!("The number of characters to indent"));
    indent_spin.set_value(indent_width as f64);
    indent_spin.connect_value_notify(move |spin| {
        c.update(|s| s.indent_width = spin.value() as i32);
    });
    indentation.add(&indent_spin);
    page.add(&indentation);

    // ── Code Overview ──
    let overview = adw::PreferencesGroup::new();
    overview.set_title(&tr!("Code Overview"));
    let show_overview_map = ctx.settings.borrow().show_overview_map;
    let c = Rc::clone(ctx);
    overview.add(&switch_row(
        "Show overview map",
        None,
        show_overview_map,
        move |on| c.update(|s| s.show_overview_map = on),
    ));
    page.add(&overview);

    // ── External Editor ──
    let external = adw::PreferencesGroup::new();
    external.set_title(&tr!("External Editor"));
    let use_system_editor = ctx.settings.borrow().use_system_editor;
    let editor_command = ctx.settings.borrow().custom_editor_command.clone();
    let c = Rc::clone(ctx);
    let editor_expander = expander_row(
        "Use custom text editor",
        Some("Choose an external text editor different to the system default"),
        !use_system_editor,
        move |enabled| c.update(|s| s.use_system_editor = !enabled),
    );
    let command_row = adw::EntryRow::new();
    command_row.set_title(&tr!("Custom Editor Command"));
    command_row.set_text(&editor_command);
    editor_expander.add_row(&command_row);
    let c = Rc::clone(ctx);
    command_row.connect_changed(move |entry| {
        c.update(|s| s.custom_editor_command = entry.text().to_string());
    });
    external.add(&editor_expander);
    page.add(&external);

    page
}

/// Convert an sRGB triple to a `gdk::RGBA` (opaque).
fn gdk_rgba(rgb: (f64, f64, f64)) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::new(rgb.0 as f32, rgb.1 as f32, rgb.2 as f32, 1.0)
}

/// Open the colour-picker dialog for one diff colour.
///
/// The dialog embeds the standard `GtkColorChooserWidget` (palette
/// grid, saturation/hue picker, numeric/hex entry — the same widget
/// behind `GtkColorDialog`) in a modal window with Cancel/Select
/// buttons, and reports the chosen colour through `on_select`.
///
/// `GtkColorDialog`/`GtkColorDialogButton` expose no palette API, and
/// GTK's stock palette stops well short of the dark theme's
/// background fills, so the chooser's palette is replaced/extended
/// with [`extended_palette`]: nine lightness steps per hue reaching
/// down to near-black chromatic colours.  That is only possible
/// through the deprecated `GtkColorChooser` interface
/// (`gtk_color_chooser_add_palette`), hence the allowance below —
/// the widget itself remains fully functional in GTK 4.x (the same
/// reasoning as the `GtkFontButton` use in `build_editor_page`).
#[allow(deprecated)]
fn open_diff_color_dialog(
    button: &gtk::Button,
    title: &str,
    initial_hex: &str,
    on_select: impl Fn(String) + 'static,
) {
    let window = gtk::Window::builder()
        .title(title)
        .modal(true)
        .default_width(500)
        .default_height(500)
        .build();
    if let Some(parent) = button
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_transient_for(Some(&parent));
        window.set_destroy_with_parent(true);
    }

    let chooser = gtk::ColorChooserWidget::builder()
        .show_editor(false)
        .build();
    chooser.set_use_alpha(false);
    if let Some(rgb) = parse_hex_rgb(initial_hex) {
        chooser.set_rgba(&gdk_rgba(rgb));
    }
    let palette: Vec<gtk::gdk::RGBA> = extended_palette().into_iter().map(gdk_rgba).collect();
    chooser.add_palette(
        gtk::Orientation::Horizontal,
        EXTENDED_PALETTE_COLUMNS as i32,
        &palette,
    );
    chooser.set_vexpand(true);

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    footer.set_halign(gtk::Align::End);
    let cancel_button = gtk::Button::with_label(&tr!("Cancel"));
    let select_button = gtk::Button::with_label(&tr!("Select"));
    select_button.add_css_class("suggested-action");
    footer.append(&cancel_button);
    footer.append(&select_button);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.append(&chooser);
    content.append(&footer);
    window.set_child(Some(&content));
    window.set_default_widget(Some(&select_button));

    // The handlers hold strong references to the window (their own
    // ancestor); the cycle breaks when the window is destroyed, so
    // the dialog stays alive while open without leaking afterwards.
    let cancel_window = window.clone();
    cancel_button.connect_clicked(move |_| cancel_window.close());
    let select_window = window.clone();
    let select_chooser = chooser.clone();
    select_button.connect_clicked(move |_| {
        let rgba = select_chooser.rgba();
        let hex = rgb_to_hex((rgba.red() as f64, rgba.green() as f64, rgba.blue() as f64));
        on_select(hex);
        select_window.close();
    });

    window.present();
}

/// Restrict a file dialog to JSON files (the settings format).
fn diff_colors_json_filter(dialog: &gtk::FileDialog) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("JSON"));
    filter.add_pattern("*.json");
    let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));
}

/// Show a modal alert for a failed diff-colour save/load.
fn show_diff_colors_alert(window: Option<&gtk::Window>, title: &str, detail: &str) {
    let alert = gtk::AlertDialog::builder()
        .message(title)
        .detail(detail)
        .build();
    alert.show(window);
}

/// Build the "Diff Colours" group: a theme preset selector, one colour
/// button per diff *base* colour (new / modified / missing) plus the
/// independent inline colour, the two contrast settings the highlight
/// colours are derived with, the current-chunk highlight intensity,
/// and a Save/Load row for keeping a custom theme in a JSON file.
///
/// Only the base colours are picked directly; chunk fills, chunk
/// edges, inline highlights and directory-row text colours are all
/// derived from them (see `crate::ui::style`).  The edge contrast
/// governs how strongly chunk outlines stand out from their fill
/// (deliberately subtle by default), while the directory contrast
/// independently governs directory-row text legibility — so edges can
/// be quiet while directory text stays at WCAG AA contrast.  Both
/// contrasts are global settings; the base colours are stored per
/// appearance (light/dark) and the buttons always show/edit the
/// *current* appearance's bases.  Clicking a button opens the colour
/// dialog (see [`open_diff_color_dialog`]), whose extended palette and
/// hex entry can express the full colour range.  The current value is
/// also shown as hex text next to each button.  Tweaking a base colour
/// switches the theme to "Custom"; changing a contrast does not.
/// Returns the group plus a sync function that refreshes all widgets
/// from the settings (used after Interface Style changes and by the
/// widget handlers themselves, guarded against re-entry).
fn build_diff_colors_group(ctx: &Rc<SettingsCtx>) -> (adw::PreferencesGroup, Rc<dyn Fn()>) {
    let group = adw::PreferencesGroup::new();
    group.set_title(&tr!("Diff Colours"));
    group.set_description(Some(&tr!(
        "Base colours used to highlight differences: one for new, \
         modified and missing content, plus the inline-change colour. \
         Chunk fills, outlines and directory-row colours are derived \
         from the bases using the contrast settings below, in both the \
         light and dark appearances. Click a colour to open the colour \
         dialog and pick an exact colour. The colours edit the \
         current appearance (light and dark are stored separately); \
         changing a colour switches the theme to Custom."
    )));

    let syncing = Rc::new(Cell::new(false));
    let sync_slot: DiffColorsSyncSlot = Rc::new(RefCell::new(None));
    let call_sync = |slot: &DiffColorsSyncSlot| {
        if let Some(sync) = slot.borrow().as_ref() {
            sync();
        }
    };

    let (initial_theme, initial_palette) = {
        let settings = ctx.settings.borrow();
        (
            settings.diff_color_theme.clone(),
            settings.resolved_diff_colors(crate::ui::style::is_dark()),
        )
    };

    // ── Theme preset selector ──
    let option_ids: Vec<String> = DIFF_COLOR_PRESETS
        .iter()
        .map(|preset| preset.id.to_string())
        .chain(std::iter::once("custom".to_string()))
        .collect();
    let option_labels: Vec<String> = DIFF_COLOR_PRESETS
        .iter()
        .map(|preset| tr!(preset.name).into_owned())
        .chain(std::iter::once(tr!("Custom").into_owned()))
        .collect();
    let label_refs: Vec<&str> = option_labels.iter().map(String::as_str).collect();
    let theme_combo = adw::ComboRow::new();
    theme_combo.set_title(&tr!("Diff Colour Theme"));
    theme_combo.set_model(Some(&gtk::StringList::new(&label_refs)));
    let initial_pos = option_ids
        .iter()
        .position(|id| id == &initial_theme)
        .unwrap_or(0) as u32;
    theme_combo.set_selected(initial_pos);

    let option_ids_rc = Rc::new(option_ids);
    {
        let c = Rc::clone(ctx);
        let syncing = Rc::clone(&syncing);
        let slot = Rc::clone(&sync_slot);
        let ids = Rc::clone(&option_ids_rc);
        theme_combo.connect_selected_notify(move |combo| {
            if syncing.get() {
                return;
            }
            if let Some(id) = ids.get(combo.selected() as usize) {
                let id = id.clone();
                c.update(|s| s.set_diff_color_theme(&id));
                call_sync(&slot);
            }
        });
    }
    group.add(&theme_combo);

    // ── Colour buttons ──
    // Each button shows a swatch of the current colour and opens the
    // colour dialog (see `open_diff_color_dialog`) on click.  The hex
    // text next to it makes the current (possibly near-black) value
    // readable at a glance.
    let mut buttons: Vec<(
        &'static str,
        Rc<RefCell<String>>,
        gtk::DrawingArea,
        gtk::Label,
    )> = Vec::new();
    for &key in DIFF_COLOR_KEYS {
        let (title, subtitle) = match key {
            "new" => ("New Lines", "Inserted and deleted chunks, new files"),
            "modified" => ("Modified Lines", "Replaced chunks, modified files"),
            "missing" => ("Missing Lines", "Conflict chunks, missing files"),
            "inline" => ("Inline Changes", "Changed text within a chunk"),
            _ => (key, ""),
        };
        let title_string = tr!(title).into_owned();
        let row = adw::ActionRow::new();
        row.set_title(&title_string);
        if !subtitle.is_empty() {
            row.set_subtitle(&tr!(subtitle));
        }

        let initial_rgb = initial_palette.get_color(key).and_then(parse_hex_rgb);
        let initial_hex = initial_rgb.map(rgb_to_hex).unwrap_or_default();

        // Colour chip drawn directly: a CSS provider per swatch would
        // need the deprecated `style_context()` API.
        let swatch_hex = Rc::new(RefCell::new(initial_hex.clone()));
        let draw_hex = Rc::clone(&swatch_hex);
        let swatch = gtk::DrawingArea::new();
        swatch.set_size_request(38, 24);
        swatch.set_draw_func(move |_area, cr, width, height| {
            let Some((r, g, b)) = parse_hex_rgb(&draw_hex.borrow()) else {
                return;
            };
            cr.rectangle(0.5, 0.5, width as f64 - 1.0, height as f64 - 1.0);
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
            let _ = cr.stroke();
        });

        let button = gtk::Button::new();
        button.set_child(Some(&swatch));
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some(&tr!("Choose colour")));

        let hex_label = gtk::Label::new(Some(&initial_hex));
        hex_label.add_css_class("dim-label");
        hex_label.set_valign(gtk::Align::Center);
        row.add_suffix(&hex_label);
        row.add_suffix(&button);

        let c = Rc::clone(ctx);
        let slot = Rc::clone(&sync_slot);
        let dialog_title = title_string.clone();
        let initial_label = hex_label.clone();
        button.connect_clicked(move |button| {
            let initial_hex = initial_label.text().to_string();
            let c = Rc::clone(&c);
            let slot = Rc::clone(&slot);
            open_diff_color_dialog(button, &dialog_title, &initial_hex, move |hex| {
                let dark = crate::ui::style::is_dark();
                c.update(|s| s.customize_diff_color(dark, key, hex));
                call_sync(&slot);
            });
        });
        buttons.push((key, swatch_hex, swatch, hex_label));
        group.add(&row);
    }

    // ── Contrast settings ──
    // The derived chunk edges and directory-row text colours are
    // computed to these WCAG contrast ratios (see `crate::ui::style`).
    // They are global preferences: the derivation adapts them to each
    // appearance's background, and changing them does not mark the
    // colour theme "custom".
    let edge_spin = adw::SpinRow::with_range(1.0, 3.0, 0.05);
    edge_spin.set_title(&tr!("Highlight Edge Contrast"));
    edge_spin.set_subtitle(&tr!(
        "Contrast of chunk outlines against their fill (lower is subtler)"
    ));
    edge_spin.set_digits(2);
    edge_spin.set_value(ctx.settings.borrow().diff_edge_contrast_clamped());
    {
        let c = Rc::clone(ctx);
        let syncing = Rc::clone(&syncing);
        edge_spin.connect_value_notify(move |spin| {
            if syncing.get() {
                return;
            }
            c.update(|s| s.set_diff_edge_contrast(spin.value()));
        });
    }
    group.add(&edge_spin);

    let directory_spin = adw::SpinRow::with_range(1.0, 7.0, 0.1);
    directory_spin.set_title(&tr!("Directory Text Contrast"));
    directory_spin.set_subtitle(&tr!(
        "Contrast of directory-comparison row colours against the background (4.5 = WCAG AA)"
    ));
    directory_spin.set_digits(1);
    directory_spin.set_value(ctx.settings.borrow().diff_directory_contrast_clamped());
    {
        let c = Rc::clone(ctx);
        let syncing = Rc::clone(&syncing);
        directory_spin.connect_value_notify(move |spin| {
            if syncing.get() {
                return;
            }
            c.update(|s| s.set_diff_directory_contrast(spin.value()));
        });
    }
    group.add(&directory_spin);

    // ── Current-chunk highlight intensity ──
    let alpha_spin = adw::SpinRow::with_range(0.0, 100.0, 1.0);
    alpha_spin.set_title(&tr!("Current Chunk Highlight"));
    alpha_spin.set_subtitle(&tr!(
        "Intensity of the highlight on the current chunk, in percent"
    ));
    alpha_spin.set_value(initial_palette.current_chunk_alpha_clamped() * 100.0);
    {
        let c = Rc::clone(ctx);
        let syncing = Rc::clone(&syncing);
        let slot = Rc::clone(&sync_slot);
        alpha_spin.connect_value_notify(move |spin| {
            if syncing.get() {
                return;
            }
            let dark = crate::ui::style::is_dark();
            let alpha = spin.value() / 100.0;
            c.update(|s| s.customize_current_chunk_alpha(dark, alpha));
            call_sync(&slot);
        });
    }
    group.add(&alpha_spin);

    // ── Save / Load ──
    // Selecting a preset overwrites the custom palettes, so a
    // hand-tuned theme survives a preset switch only if it was saved
    // to a file first.  Save exports the currently effective colours
    // (both appearances, plus the contrast settings) as JSON — the
    // same format as the settings file; Load reads such a file back
    // (a full settings.json works too) and installs it as the custom
    // theme.
    let file_row = adw::ActionRow::new();
    file_row.set_title(&tr!("Custom Diff Colours"));
    file_row.set_subtitle(&tr!(
        "Save the current diff colours (both appearances, with the contrast settings) to a JSON file, or load them back — e.g. to keep a custom theme when switching presets"
    ));
    let file_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    file_buttons.set_valign(gtk::Align::Center);
    let save_button = gtk::Button::with_label(&tr!("Save..."));
    save_button.add_css_class("flat");
    let load_button = gtk::Button::with_label(&tr!("Load..."));
    load_button.add_css_class("flat");
    file_buttons.append(&save_button);
    file_buttons.append(&load_button);
    file_row.add_suffix(&file_buttons);
    {
        let c = Rc::clone(ctx);
        save_button.connect_clicked(move |button| {
            let json = match c.settings.borrow().diff_colors_to_json() {
                Ok(json) => json,
                Err(err) => {
                    log::warn!("Could not serialise diff colours: {err}");
                    return;
                }
            };
            let dialog = gtk::FileDialog::builder()
                .modal(true)
                .title(tr!("Save Diff Colours").as_ref())
                .initial_name("meld-diff-colours.json")
                .accept_label(tr!("_Save").as_ref())
                .build();
            diff_colors_json_filter(&dialog);
            let window = button
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok());
            glib::spawn_future_local(async move {
                match dialog.save_future(window.as_ref()).await {
                    Ok(file) => {
                        if let Some(path) = file.path() {
                            if let Err(err) = std::fs::write(&path, &json) {
                                log::warn!(
                                    "Could not save diff colours to {}: {err}",
                                    path.display()
                                );
                                show_diff_colors_alert(
                                    window.as_ref(),
                                    &tr!("Could not save diff colours"),
                                    &err.to_string(),
                                );
                            }
                        }
                    }
                    Err(err) => log::warn!("FileDialog error: {err}"),
                }
            });
        });
    }
    {
        let c = Rc::clone(ctx);
        let slot = Rc::clone(&sync_slot);
        load_button.connect_clicked(move |button| {
            let dialog = gtk::FileDialog::builder()
                .modal(true)
                .title(tr!("Load Diff Colours").as_ref())
                .accept_label(tr!("_Open").as_ref())
                .build();
            diff_colors_json_filter(&dialog);
            let window = button
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok());
            let c = Rc::clone(&c);
            let slot = Rc::clone(&slot);
            glib::spawn_future_local(async move {
                match dialog.open_future(window.as_ref()).await {
                    Ok(file) => {
                        let Some(path) = file.path() else {
                            log::warn!("Selected diff-colours file has no local path");
                            return;
                        };
                        let result = std::fs::read_to_string(&path)
                            .map_err(|err| err.to_string())
                            .and_then(|text| {
                                let mut result = Ok(());
                                c.update(|s| result = s.load_diff_colors_from_json(&text));
                                result.map_err(|err| err.to_string())
                            });
                        match result {
                            Ok(()) => call_sync(&slot),
                            Err(message) => {
                                log::warn!(
                                    "Could not load diff colours from {}: {message}",
                                    path.display()
                                );
                                show_diff_colors_alert(
                                    window.as_ref(),
                                    &tr!("Could not load diff colours"),
                                    &message,
                                );
                            }
                        }
                    }
                    Err(err) => log::warn!("FileDialog error: {err}"),
                }
            });
        });
    }
    group.add(&file_row);

    // ── Sync: refresh every widget from the settings ──
    let sync: Rc<dyn Fn()> = {
        let c = Rc::clone(ctx);
        let syncing = Rc::clone(&syncing);
        let ids = Rc::clone(&option_ids_rc);
        let theme_combo = theme_combo.clone();
        let alpha_spin = alpha_spin.clone();
        let edge_spin = edge_spin.clone();
        let directory_spin = directory_spin.clone();
        Rc::new(move || {
            syncing.set(true);
            let dark = crate::ui::style::is_dark();
            let (theme, palette, edge_contrast, directory_contrast) = {
                let settings = c.settings.borrow();
                (
                    settings.diff_color_theme.clone(),
                    settings.resolved_diff_colors(dark),
                    settings.diff_edge_contrast_clamped(),
                    settings.diff_directory_contrast_clamped(),
                )
            };
            if let Some(pos) = ids.iter().position(|id| id == &theme) {
                theme_combo.set_selected(pos as u32);
            }
            for (key, swatch_hex, swatch, hex_label) in &buttons {
                if let Some(rgb) = palette.get_color(key).and_then(parse_hex_rgb) {
                    let hex = rgb_to_hex(rgb);
                    *swatch_hex.borrow_mut() = hex.clone();
                    swatch.queue_draw();
                    hex_label.set_text(&hex);
                }
            }
            alpha_spin.set_value(palette.current_chunk_alpha_clamped() * 100.0);
            edge_spin.set_value(edge_contrast);
            directory_spin.set_value(directory_contrast);
            syncing.set(false);
        })
    };
    *sync_slot.borrow_mut() = Some(Rc::clone(&sync));

    (group, sync)
}

fn build_folder_page(
    ctx: &Rc<SettingsCtx>,
    keep_alive: &Rc<RefCell<Vec<Box<dyn std::any::Any>>>>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&tr!("Folder Comparison"));
    page.set_icon_name(Some("folder-symbolic"));

    // ── Comparison Options ──
    let options = adw::PreferencesGroup::new();
    options.set_title(&tr!("Comparison Options"));
    let shallow = ctx.settings.borrow().folder_shallow_comparison;
    let c = Rc::clone(ctx);
    let shallow_expander = expander_row(
        "Compare files based only on size and timestamp",
        None,
        shallow,
        move |enabled| c.update(|s| s.folder_shallow_comparison = enabled),
    );
    let resolution = ctx.settings.borrow().folder_time_resolution;
    let resolution_id = match resolution {
        1 => "one_ns",
        100 => "onehundred_ns",
        1_000_000_000 => "one_s",
        2_000_000_000 => "two_s",
        -1 => "ignore",
        _ => "onehundred_ns",
    };
    let c = Rc::clone(ctx);
    let resolution_row = combo_row(
        "Timestamp resolution",
        None,
        &[
            ("one_ns", "1ns (ext4)"),
            ("onehundred_ns", "100ns (NTFS)"),
            ("one_s", "1s (ext2/ext3)"),
            ("two_s", "2s (VFAT)"),
            ("ignore", "Ignore timestamp"),
        ],
        resolution_id,
        move |id| {
            let value = match id {
                "one_ns" => 1,
                "onehundred_ns" => 100,
                "one_s" => 1_000_000_000,
                "two_s" => 2_000_000_000,
                _ => -1,
            };
            c.update(|s| s.folder_time_resolution = value);
        },
    );
    shallow_expander.add_row(&resolution_row);
    options.add(&shallow_expander);
    page.add(&options);

    // ── Ignore symbolic links ──
    let symlinks_group = adw::PreferencesGroup::new();
    let ignore_symlinks = ctx.settings.borrow().folder_ignore_symlinks;
    let c = Rc::clone(ctx);
    symlinks_group.add(&switch_row(
        "Ignore symbolic links",
        None,
        ignore_symlinks,
        move |on| c.update(|s| s.folder_ignore_symlinks = on),
    ));
    page.add(&symlinks_group);

    // ── Apply text filters during folder comparisons ──
    let filter_group = adw::PreferencesGroup::new();
    let filter_text = ctx.settings.borrow().folder_filter_text;
    let c = Rc::clone(ctx);
    let filter_switch = switch_row(
        "Apply text filters during folder comparisons",
        Some("Enabling text filters will make comparing large files much slower"),
        filter_text,
        move |on| c.update(|s| s.folder_filter_text = on),
    );
    // Disabled while shallow comparison is active (mirrors the original's
    // inverted sensitivity binding).
    filter_switch.set_sensitive(!shallow);
    let filter_switch_weak = filter_switch.downgrade();
    shallow_expander.connect_enable_expansion_notify(move |row| {
        let enabled = row.enables_expansion();
        if let Some(switch) = filter_switch_weak.upgrade() {
            switch.set_sensitive(!enabled);
        }
    });
    filter_group.add(&filter_switch);
    page.add(&filter_group);

    // ── Visible Columns ──
    let columns_group = adw::PreferencesGroup::new();
    columns_group.set_title(&tr!("Visible Columns"));
    let columns = ctx.settings.borrow().folder_columns.clone();
    let c = Rc::clone(ctx);
    let column_list = column_list::ColumnList::new(&columns, move |columns| {
        c.update(|s| s.folder_columns = columns);
    });
    columns_group.add(&column_list.widget());
    // Keep the ColumnList alive for as long as the dialog (its row
    // handlers hold weak references to its bookkeeping state).
    keep_alive.borrow_mut().push(Box::new(column_list));
    page.add(&columns_group);

    page
}

fn build_vc_page(ctx: &Rc<SettingsCtx>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&tr!("Version Control"));
    page.set_icon_name(Some("git-symbolic"));

    // ── Version Comparisons ──
    let comparisons = adw::PreferencesGroup::new();
    comparisons.set_title(&tr!("Version Comparisons"));
    let left_is_local = ctx.settings.borrow().vc_left_is_local;
    let order_id = if left_is_local { "llrr" } else { "lrrl" };
    let c = Rc::clone(ctx);
    comparisons.add(&combo_row(
        "Order when Comparing File Revisions",
        None,
        &[
            ("lrrl", "Left is remote, right is local"),
            ("llrr", "Left is local, right is remote"),
        ],
        order_id,
        move |id| c.update(|s| s.vc_left_is_local = id == "llrr"),
    ));
    let merge_order = ctx.settings.borrow().vc_merge_file_order.clone();
    let c = Rc::clone(ctx);
    comparisons.add(&combo_row(
        "Order when Merging Files",
        None,
        &[
            ("remote-merge-local", "Remote, merge, local"),
            ("local-merge-remote", "Local, merge, remote"),
        ],
        &merge_order,
        move |id| c.update(|s| s.vc_merge_file_order = id.to_string()),
    ));
    page.add(&comparisons);

    // ── Commit Message ──
    let commit = adw::PreferencesGroup::new();
    commit.set_title(&tr!("Commit Message"));
    let show_margin = ctx.settings.borrow().vc_show_commit_margin;
    let c = Rc::clone(ctx);
    let margin_switch = switch_row("Show right margin", None, show_margin, move |on| {
        c.update(|s| s.vc_show_commit_margin = on);
    });
    let commit_margin = ctx.settings.borrow().vc_commit_margin;
    let c = Rc::clone(ctx);
    let margin_spin = adw::SpinRow::with_range(70.0, 120.0, 1.0);
    margin_spin.set_title(&tr!("Margin position"));
    margin_spin.set_value(commit_margin as f64);
    margin_spin.set_sensitive(show_margin);
    margin_spin.connect_value_notify(move |spin| {
        c.update(|s| s.vc_commit_margin = spin.value() as i32);
    });
    let break_lines = ctx.settings.borrow().vc_break_commit_message;
    let c = Rc::clone(ctx);
    let break_switch = switch_row(
        "Automatically break lines at right margin on commit",
        None,
        break_lines,
        move |on| c.update(|s| s.vc_break_commit_message = on),
    );
    break_switch.set_sensitive(show_margin);
    // Sensitivity wiring (mirrors the original's value-before-sensitivity
    // GSettings bindings).
    let margin_spin_weak = margin_spin.downgrade();
    let break_switch_weak = break_switch.downgrade();
    margin_switch.connect_active_notify(move |row| {
        let active = row.is_active();
        if let Some(spin) = margin_spin_weak.upgrade() {
            spin.set_sensitive(active);
        }
        if let Some(switch) = break_switch_weak.upgrade() {
            switch.set_sensitive(active);
        }
    });
    commit.add(&margin_switch);
    commit.add(&margin_spin);
    commit.add(&break_switch);
    page.add(&commit);

    page
}

fn build_filters_page(ctx: &Rc<SettingsCtx>, flushes: &FlushSink) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.set_title(&tr!("Filters"));
    page.set_icon_name(Some("view-list-symbolic"));

    // ── Filename filters ──
    let file_group = adw::PreferencesGroup::new();
    file_group.set_title(&tr!("Filename filters"));
    file_group.set_description(Some(&tr!(
        "When performing directory comparisons, you may filter out files and \
         directories by name. Each pattern is a list of shell style wildcards \
         separated by spaces."
    )));
    let filename_filters = ctx.settings.borrow().filename_filters.clone();
    let c = Rc::clone(ctx);
    let file_filters = filter_list::FilterList::new(
        &filename_filters,
        true,
        move |entries| {
            c.update(|s| s.filename_filters = entries);
        },
        Some(flushes),
    );
    file_filters.widget().set_vexpand(true);
    file_group.add(&file_filters.widget());
    page.add(&file_group);

    // ── Change trimming ──
    let trimming = adw::PreferencesGroup::new();
    trimming.set_title(&tr!("Change trimming"));
    let ignore_blank_lines = ctx.settings.borrow().ignore_blank_lines;
    let c = Rc::clone(ctx);
    trimming.add(&switch_row(
        "Trim blank line differences from the start and end of changes",
        Some(
            "Removing blank lines can simplify comparisons, and can combine \
             with text filters to fully remove changes.",
        ),
        ignore_blank_lines,
        move |on| c.update(|s| s.ignore_blank_lines = on),
    ));
    page.add(&trimming);

    // ── Text filters ──
    let text_group = adw::PreferencesGroup::new();
    text_group.set_title(&tr!("Text filters"));
    text_group.set_description(Some(&tr!(
        "When performing file comparisons, you may ignore certain types of \
         changes. Each pattern here is a regular expression which replaces \
         matching text with the empty string before comparison is performed. \
         If the expression contains groups, only the groups are replaced. \
         See the user manual for more details."
    )));
    let text_filters = ctx.settings.borrow().text_filters.clone();
    let c = Rc::clone(ctx);
    let text_filters_widget = filter_list::FilterList::new(
        &text_filters,
        false,
        move |entries| {
            c.update(|s| s.text_filters = entries);
        },
        Some(flushes),
    );
    text_filters_widget.widget().set_vexpand(true);
    text_group.add(&text_filters_widget.widget());
    page.add(&text_group);

    page
}
