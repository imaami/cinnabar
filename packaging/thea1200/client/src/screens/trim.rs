//! Cuts Bedrock's screen files and the font down to what the console shows.
//!
//! The files also describe the store, the settings and dozens of other screens, and the font
//! draws every language. All of it takes more memory than the console can spare.

use anyhow::{Context, Result};
use assets::{
    RuntimeFontCatalog, RuntimeUiAssets, UiAtlasPage, UiFile, UiTexturePlacement, encode_ui_catalog,
};
use json_ui::{Catalog, GLOBAL_VARIABLES_PATH, RawControl, UI_DEFS_PATH};
use protocol::WindowKind;
use serde_json::{Map, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use ui_screens::container_kinds::{storage_kind, window_kind};
use ui_screens::containers::ScreenLayout;
use ui_screens::sign_editor::{SIGN_SCREEN, SIGN_TEXT_BOXES};

/// Textures of up to this many pixels stay even when no kept definition names them, since code
/// draws some of them and definitions put some of the names together.
const SMALL_TEXTURE: u32 = 1024;

const PAGE_WIDTH: u16 = 1024;

/// `font` without the Chinese, Japanese and Korean characters, which fill most of its pages.
pub fn keep_alphabets(font: &RuntimeFontCatalog) -> RuntimeFontCatalog {
    let is_kept = |character| character < '\u{3000}' || character == char::REPLACEMENT_CHARACTER;
    font.subset(is_kept).repacked()
}

/// Every screen the console shows: the inventory, each container, a sign and the HUD under them.
pub fn shown_screens() -> BTreeSet<&'static str> {
    let book = false;
    let own = [
        ScreenLayout::Personal { book },
        ScreenLayout::Workbench { book },
        ScreenLayout::Book,
    ];
    let windows = (i8::MIN..=i8::MAX)
        .filter_map(WindowKind::from_window_type)
        .filter_map(window_kind);
    let blocks = [None, Some("Barrel"), Some("EnderChest"), Some("ShulkerBox")];
    let storage = [27, 54]
        .into_iter()
        .flat_map(|slots| blocks.map(|block| storage_kind(slots, block)));
    own.into_iter()
        .map(|layout| layout.screen().0)
        .chain(windows.chain(storage).map(|kind| kind.screen))
        .chain([
            SIGN_SCREEN,
            "hud.hud_screen",
            "hud_crosshair.hud_crosshair_screen",
        ])
        .collect()
}

/// `assets` with only the definitions `screens` lead to and the textures those name. The text boxes
/// of signs stay too, since code puts them into their screen.
///
/// Pictures in files of their own go as well. These screens name just one, the bar of a progress
/// dialog they never open, and it would take two pages of 4 MB.
pub fn keep_screens(assets: &RuntimeUiAssets, screens: &BTreeSet<&str>) -> Result<RuntimeUiAssets> {
    let files = assets.ui_files();
    let catalog = Catalog::from_files(files.iter().map(|file| (&*file.path, &*file.bytes)))
        .context("parse the screen files")?;
    let mut namespaces = BTreeMap::<&str, Map<String, Value>>::new();
    let mut strings = BTreeSet::new();
    for control in reachable(&catalog, screens.iter().copied().chain(SIGN_TEXT_BOXES)) {
        let (key, body) = member(control);
        let definitions = namespaces.entry(&control.owner_ns).or_default();
        definitions.insert(key, body);
        for_each_string(control, &mut |text| {
            strings.insert(text);
        });
    }
    // The files keep their names and index, by which the built-in HUD is laid over them.
    let mut kept = Vec::new();
    for file in files {
        let bytes = if [GLOBAL_VARIABLES_PATH, UI_DEFS_PATH].contains(&&*file.path) {
            Arc::clone(&file.bytes)
        } else if let Some(namespace) = namespace(&file.bytes)
            && let Some(mut definitions) = namespaces.remove(&*namespace)
        {
            definitions.insert("namespace".into(), namespace.into());
            serde_json::to_vec(&definitions)?.into()
        } else {
            continue;
        };
        let path = file.path.clone();
        kept.push(UiFile { path, bytes });
    }

    let textures = assets.textures().iter().filter(|texture| {
        let small = u32::from(texture.width) * u32::from(texture.height) <= SMALL_TEXTURE;
        small || strings.contains(&*texture.path)
    });
    let (page, textures) = repack(assets, textures);
    let sidecars: Vec<_> = assets
        .sidecars()
        .map(|sidecar| (sidecar.path.into(), sidecar.meta))
        .collect();
    let manifest = assets.source_manifest_sha256();
    let bytes = encode_ui_catalog(manifest, &[page], &textures, &sidecars, &kept);
    bytes
        .and_then(|bytes| RuntimeUiAssets::decode(&bytes))
        .context("cut down the screen files")
}

/// The definitions the controls in `roots` lead to, themselves included.
fn reachable<'a>(
    catalog: &'a Catalog,
    roots: impl Iterator<Item = &'a str>,
) -> Vec<&'a RawControl> {
    let mut named = BTreeMap::<&str, Vec<&RawControl>>::new();
    for control in catalog.controls() {
        named.entry(&control.name).or_default().push(control);
    }
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    let mut waiting: Vec<&str> = roots.collect();
    while let Some(text) = waiting.pop() {
        // Any string may name other definitions, as a base, a factory's product or the value of
        // a variable. A name without a namespace belongs to whichever file uses the variable.
        let target = text.rsplit_once('@').map_or(text, |(_, base)| base);
        let (namespace, name) = match target.split_once('.') {
            Some((namespace, name)) => (Some(namespace), name),
            None => (None, target),
        };
        for control in named.get(name).into_iter().flatten().copied() {
            let wanted = namespace.is_none_or(|namespace| namespace == control.owner_ns);
            if wanted && seen.insert((control.owner_ns.as_str(), name)) {
                found.push(control);
                for_each_string(control, &mut |text| waiting.push(text));
            }
        }
    }
    found
}

/// Calls `visit` with each string in `control` and the controls under it.
fn for_each_string<'a>(control: &'a RawControl, visit: &mut impl FnMut(&'a str)) {
    fn in_value<'a>(value: &'a Value, visit: &mut impl FnMut(&'a str)) {
        match value {
            Value::String(text) => visit(text),
            Value::Array(items) => items.iter().for_each(|item| in_value(item, visit)),
            Value::Object(members) => {
                for (key, member) in members {
                    visit(key);
                    in_value(member, visit);
                }
            }
            _ => {}
        }
    }
    control.base.iter().for_each(|base| visit(base));
    control
        .props
        .values()
        .for_each(|value| in_value(value, visit));
    for child in &control.children {
        for_each_string(child, visit);
    }
}

/// `control` as its file's JSON object holds it.
fn member(control: &RawControl) -> (String, Value) {
    let key = match &control.base {
        Some(base) => format!("{}@{base}", control.name),
        None => control.name.clone(),
    };
    let mut body = control.props.clone();
    if control.has_controls && !body.contains_key("controls") {
        let children = control.children.iter();
        let children = children.map(|child| Value::Object(Map::from_iter([member(child)])));
        body.insert("controls".into(), children.collect());
    }
    (key, Value::Object(body))
}

/// The namespace a screen file declares at its start.
fn namespace(file: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(file);
    let (_, rest) = text.split_once("\"namespace\"")?;
    let (_, rest) = rest.split_once('"')?;
    Some(rest.split_once('"')?.0.to_owned())
}

/// Moves `textures` from the pages of `assets` onto one page of their own.
fn repack<'a>(
    assets: &RuntimeUiAssets,
    textures: impl Iterator<Item = &'a UiTexturePlacement>,
) -> (UiAtlasPage, Vec<UiTexturePlacement>) {
    let mut moves: Vec<_> = textures.map(|old| (old, old.clone())).collect();
    moves.sort_by_key(|(old, _)| Reverse(old.height));
    // Rows of textures, one clear pixel apart.
    let (mut x, mut y, mut row_height) = (0, 0, 0);
    for (old, new) in &mut moves {
        if x + old.width > PAGE_WIDTH {
            (x, y, row_height) = (0, y + row_height, 0);
        }
        (new.page, new.x, new.y) = (0, x, y);
        x += old.width + 1;
        row_height = row_height.max(old.height + 1);
    }
    let (width, height) = (
        usize::from(PAGE_WIDTH),
        usize::from((y + row_height).max(1)),
    );
    let mut rgba8 = vec![0; width * height * 4];
    for (old, new) in &moves {
        let source = &assets.atlas_pages()[usize::from(old.page)];
        let length = usize::from(old.width) * 4;
        for row in 0..usize::from(old.height) {
            let from = (usize::from(old.y) + row) * source.width as usize + usize::from(old.x);
            let to = (usize::from(new.y) + row) * width + usize::from(new.x);
            rgba8[to * 4..][..length].copy_from_slice(&source.rgba8[from * 4..][..length]);
        }
    }
    let page = UiAtlasPage {
        width: width as u32,
        height: height as u32,
        rgba8: rgba8.into(),
    };
    let mut placements: Vec<_> = moves.into_iter().map(|(_, new)| new).collect();
    placements.sort_by(|a, b| a.path.cmp(&b.path));
    (page, placements)
}
