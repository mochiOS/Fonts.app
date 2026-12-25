use appcore::viewkit::theme::component_metrics::type_sample as ui_size;
use appcore::viewkit::theme::SpacingTokens as UiSpacing;
use crate::model::{FaceKey, Filter, Model};
use appcore::fonts::{self, Catalogue, FontFile, Locations};
use appcore::localization::Language;
use appcore::prelude::*;
use appcore::viewkit::{
    edge_insets::EdgeInsets,
    event::{EventContext, EventResult, ViewEvent},
    view::{Constraints, MeasureContext, PaintContext},
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const ENGLISH: &str = "The quick brown fox jumps over the lazy dog.";
const JAPANESE: &str = "あーかい狐と緑のたっぬっき～";
#[cfg(test)]
const ROW: f32 = Theme::LIGHT.layout.settings_row_height;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    Refresh,
    OpenDocument,
    InstallPreview,
    Install,
    InstallPath(PathBuf),
    Family(String),
    Face(FaceKey),
    Filter(Filter),
    English,
    Japanese,
    Back,
    Toggle,
    AskRemove,
    CancelRemove,
    ConfirmRemove,
}
struct Work {
    catalogue: Catalogue,
    notice: String,
    error: Option<String>,
    preferred: Option<FaceKey>,
    preview: Option<fonts::FontPreview>,
}
enum Incoming {
    Path(PathBuf),
    Delegated(document::OpenedDocument),
}
struct Core {
    language: Language,
    model: RefCell<Model>,
    locations: Locations,
    pending: Rc<Cell<Option<Action>>>,
    buttons: RefCell<BTreeMap<Action, ButtonInteractionState>>,
    search: TextFieldInteractionState,
    specimen: TextFieldInteractionState,
    size: State<f32>,
    filter_selection: State<usize>,
    filter_interaction: SegmentedControlInteractionState,
    size_interaction: SliderInteractionState,
    list_scroll: ScrollState,
    detail_scroll: ScrollState,
    styles_scroll: ScrollState,
    last_query: RefCell<String>,
    receiver: RefCell<Option<Receiver<Work>>>,
    removal: RefCell<Option<FontFile>>,
    panel: RefCell<Option<OpenPanel>>,
    alert: Alert,
    incoming: RefCell<Option<Incoming>>,
    preview: RefCell<Option<fonts::FontPreview>>,
    toolbar: ActionToolbarState<Action>,
}
impl Core {
    fn text<'a>(&self, english: &'a str, japanese: &'a str) -> &'a str {
        self.language.text(english, japanese)
    }

    fn scope_label(&self, scope: fonts::Scope) -> &'static str {
        match scope {
            fonts::Scope::System => self.text("System", "システム"),
            fonts::Scope::Shared => self.text("Shared", "共有"),
            fonts::Scope::User => self.text("User", "ユーザー"),
        }
    }

    fn button(&self, label: impl Into<String>, action: Action) -> Button {
        let state = self
            .buttons
            .borrow_mut()
            .entry(action.clone())
            .or_default()
            .clone();
        let pending = self.pending.clone();
        Button::with_interaction_and_label(state, label)
            .size(ButtonSize::Small)
            .style(ButtonStyle::Ghost)
            .on_click(move || pending.set(Some(action.clone())))
    }
    fn start(&self, action: Action) {
        if self.receiver.borrow().is_some() {
            return;
        }
        let selected = self
            .model
            .borrow()
            .selected_face()
            .map(|(file, _)| file.clone());
        let confirmed = self.removal.borrow_mut().take();
        let locations = self.locations.clone();
        let language = self.language;
        let incoming = if action == Action::OpenDocument {
            self.incoming.borrow_mut().take()
        } else {
            None
        };
        let current_preview = self.preview.borrow().clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.model.borrow_mut().loading = true;
        let result = std::thread::Builder::new()
            .name("font-library".into())
            .spawn(move || {
                let mut preferred = None;
                let mut preview = None;
                let operation = match action {
                    Action::OpenDocument => (|| {
                        let opened = match incoming
                            .ok_or_else(|| std::io::Error::other(language.text("No font file was supplied.", "フォントファイルが指定されていません。")))?
                        {
                            Incoming::Path(path) => fonts::FontPreview::open(&locations, &path)?,
                            Incoming::Delegated(document) => {
                                let bytes =
                                    document.read_to_end_limited(fonts::MAX_FONT_BYTES as usize)?;
                                fonts::FontPreview::from_bytes(&locations, &document.path, &bytes)?
                            }
                        };
                        preview = Some(opened);
                        Ok(language.text("Preview only. Choose Install to add this font.", "プレビュー表示です。このフォントを使うにはインストールしてください。").to_string())
                    })(),
                    Action::InstallPreview => current_preview
                        .as_ref()
                        .ok_or_else(|| std::io::Error::other(language.text("Open a font file first.", "先にフォントファイルを開いてください。")))
                        .and_then(|preview| preview.install(&locations))
                        .map(|file| {
                            preferred = file.faces.first().map(|face| FaceKey::new(&file, face));
                            match language {
                                Language::English => format!("Installed {}.", file.faces[0].family),
                                Language::Japanese => format!("{}をインストールしました。", file.faces[0].family),
                            }
                        }),
                    Action::Refresh => Ok(language.text("Font library refreshed.", "フォントライブラリを更新しました。").to_string()),
                    Action::InstallPath(path) => fonts::install(&locations, &path).map(|file| {
                        preferred = file.faces.first().map(|face| FaceKey::new(&file, face));
                        match language {
                                Language::English => format!("Installed {}.", file.faces[0].family),
                                Language::Japanese => format!("{}をインストールしました。", file.faces[0].family),
                            }
                    }),
                    Action::Toggle => selected
                        .as_ref()
                        .ok_or_else(|| std::io::Error::other(language.text("Select a user font first.", "ユーザーフォントを選択してください。")))
                        .and_then(|file| {
                            fonts::set_enabled(&locations, file, !file.enabled).map(|_| {
                                if file.enabled {
                                    language.text("Font disabled.", "フォントを無効にしました。")
                                } else {
                                    language.text("Font enabled.", "フォントを有効にしました。")
                                }
                                .into()
                            })
                        }),
                    Action::ConfirmRemove => confirmed
                        .as_ref()
                        .ok_or_else(|| std::io::Error::other(language.text("Removal was cancelled.", "削除をキャンセルしました。")))
                        .and_then(|file| {
                            fonts::remove(&locations, file).map(|_| language.text("Font file removed.", "フォントファイルを削除しました。").into())
                        }),
                    _ => return,
                };
                let (notice, error) = match operation {
                    Ok(message) => (message, None),
                    Err(error) => (
                        language.text("Font library was not changed as requested.", "フォントライブラリを変更できませんでした。").into(),
                        Some(error.to_string()),
                    ),
                };
                let _ = sender.send(Work {
                    catalogue: fonts::catalogue(&locations),
                    notice,
                    error,
                    preferred,
                    preview,
                });
            });
        match result {
            Ok(_) => *self.receiver.borrow_mut() = Some(receiver),
            Err(error) => {
                let mut model = self.model.borrow_mut();
                model.loading = false;
                model.notice = self.text("Could not start font operation.", "フォントの処理を開始できませんでした。").into();
                self.alert.present_error(&model.notice, error.to_string());
            }
        }
    }
    fn poll(&self) {
        let next = self.receiver.borrow().as_ref().map(Receiver::try_recv);
        match next {
            Some(Ok(mut work)) => {
                self.receiver.borrow_mut().take();
                let installed = work.preferred.is_some();
                let opened = work.preview.is_some();
                if installed {
                    self.preview.borrow_mut().take();
                }
                if let Some(preview) = work.preview.take() {
                    *self.preview.borrow_mut() = Some(preview);
                }
                if let Some(preview) = self.preview.borrow().as_ref() {
                    if opened {
                        work.preferred = preview
                            .file
                            .faces
                            .first()
                            .map(|face| FaceKey::new(&preview.file, face));
                    }
                    work.catalogue.files.push(preview.file.clone());
                }
                if installed || opened {
                    self.search.set_value("");
                    self.last_query.borrow_mut().clear();
                }
                let mut model = self.model.borrow_mut();
                if installed {
                    model.filter = Filter::User;
                    self.filter_selection.set(1);
                }
                if opened {
                    model.filter = Filter::All;
                    self.filter_selection.set(0);
                }
                model.update(work.catalogue, &self.search.value(), work.preferred);
                if installed || opened {
                    model.detail_open = true;
                }
                model.notice = if model.catalogue.warnings.is_empty() {
                    work.notice
                } else {
                    format!("{} {}", work.notice,
                        self.text("Some font files were skipped.", "一部のフォントファイルをスキップしました。"))
                };
                if let Some(error) = work.error {
                    self.alert.present_error(self.text("Font operation failed", "フォントの処理に失敗しました"), error);
                }
                let names = model
                    .families
                    .iter()
                    .map(|family| family.name.as_str())
                    .collect::<std::collections::BTreeSet<_>>();
                self.buttons.borrow_mut().retain(|action, _| match action {
                    Action::Family(name) => names.contains(name.as_str()),
                    Action::Face(key) => model.resolve(key).is_some(),
                    _ => true,
                });
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.receiver.borrow_mut().take();
                let mut model = self.model.borrow_mut();
                model.loading = false;
                model.notice = self.text("The font operation stopped. Try Refresh again.", "フォントの処理が停止しました。再読み込みしてください。").into();
            }
            _ => {}
        }
        if self.receiver.borrow().is_none() && self.incoming.borrow().is_some() {
            self.start(Action::OpenDocument);
        }
    }
    fn apply(&self) -> bool {
        let mut changed = false;
        let query = self.search.value();
        if *self.last_query.borrow() != query {
            self.model.borrow_mut().reconcile(&query);
            *self.last_query.borrow_mut() = query.clone();
            self.list_scroll.reset();
            changed = true;
        }
        let Some(action) = self.pending.take() else {
            return changed;
        };
        if self.model.borrow().loading
            && !matches!(
                action,
                Action::Family(_)
                    | Action::Face(_)
                    | Action::Filter(_)
                    | Action::Back
                    | Action::English
                    | Action::Japanese
            )
        {
            return changed;
        }
        match action {
            Action::Refresh
            | Action::OpenDocument
            | Action::InstallPreview
            | Action::InstallPath(_)
            | Action::Toggle
            | Action::ConfirmRemove => self.start(action),
            Action::Install => {
                if let Some(panel) = self.panel.borrow().as_ref() {
                    panel.show();
                }
            }
            Action::Family(name) => {
                self.model.borrow_mut().select(&name, &query);
                self.detail_scroll.reset();
                self.styles_scroll.reset();
            }
            Action::Face(key) => {
                self.model.borrow_mut().face = Some(key);
                self.detail_scroll.reset();
            }
            Action::Filter(filter) => {
                let mut model = self.model.borrow_mut();
                model.filter = filter;
                self.filter_selection.set(match filter {
                    Filter::All => 0,
                    Filter::User => 1,
                    Filter::System => 2,
                });
                model.reconcile(&query);
                self.list_scroll.reset();
            }
            Action::English => self.specimen.set_value(ENGLISH),
            Action::Japanese => self.specimen.set_value(JAPANESE),
            Action::Back => self.model.borrow_mut().detail_open = false,
            Action::AskRemove => {
                let file = self
                    .model
                    .borrow()
                    .selected_face()
                    .map(|(file, _)| file.clone());
                *self.removal.borrow_mut() = file.filter(|file| file.managed);
            }
            Action::CancelRemove => {
                self.removal.borrow_mut().take();
            }
        }
        true
    }
}
#[derive(Clone)]
pub struct FontsView {
    core: Rc<Core>,
}
#[derive(Clone, Copy)]
struct Frames {
    toolbar: Rect,
    body: Rect,
    sidebar: Option<Rect>,
    detail: Option<Rect>,
    footer: Rect,
}
#[derive(Clone, Copy)]
struct SidebarFrames {
    search: Rect,
    filters: Rect,
    list: Rect,
}
impl SidebarFrames {
    fn new(bounds: Rect, theme: &Theme) -> Self {
        let inset = theme.spacing.medium.min(bounds.size.width * 0.5);
        let bottom = bounds.origin.y + bounds.size.height;
        let search_y = (bounds.origin.y + theme.spacing.medium).min(bottom);
        let search = rect(
            bounds.origin.x + inset,
            search_y,
            bounds.size.width - inset * 2.0,
            theme.controls.height.min(bottom - search_y),
        );
        let filter_y = (search_y + search.size.height + theme.spacing.small).min(bottom);
        let filters = rect(
            search.origin.x,
            filter_y,
            search.size.width,
            theme.layout.segmented_control_height.min(bottom - filter_y),
        );
        let list_y = (filter_y + filters.size.height + theme.spacing.small).min(bottom);
        let list = rect(bounds.origin.x, list_y, bounds.size.width, bottom - list_y);
        Self {
            search,
            filters,
            list,
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x, y, w.max(0.0), h.max(0.0))
}
fn fill(bounds: Rect, color: Color, c: &mut PaintContext<'_>) {
    Rectangle::new()
        .color(RectangleColor::Custom(color))
        .paint(bounds, c);
}
impl Frames {
    fn new(bounds: Rect, detail: bool, theme: &Theme) -> Self {
        let top = bounds.size.height.min(theme.layout.top_bar_height);
        let bottom = (bounds.size.height - top).clamp(0.0, theme.layout.status_bar_height);
        let body = rect(
            bounds.origin.x,
            bounds.origin.y + top,
            bounds.size.width,
            bounds.size.height - top - bottom,
        );
        let (sidebar, detail) = if bounds.size.width < theme.layout.content_max_width {
            ((!detail).then_some(body), detail.then_some(body))
        } else {
            let (sidebar, _, detail) =
                split(Spacer::new(), Spacer::new(), theme).content_regions(body, theme);
            (Some(sidebar), Some(detail))
        };
        Self {
            toolbar: rect(bounds.origin.x, bounds.origin.y, bounds.size.width, top),
            body,
            sidebar,
            detail,
            footer: rect(
                bounds.origin.x,
                body.origin.y + body.size.height,
                bounds.size.width,
                bottom,
            ),
        }
    }
}
// Shared sizing policy for painting, event routing and virtualized viewport tests.
fn split<Sidebar, Detail>(
    sidebar: Sidebar,
    detail: Detail,
    theme: &Theme,
) -> NavigationSplitView<Sidebar, Detail> {
    NavigationSplitView::new(sidebar, detail)
        .adaptive_sidebar(theme)
        .minimum_detail_width(ui_size::DETAIL_MIN)
        .sidebar_insets(EdgeInsets::ZERO)
        .shows_divider(false)
}
impl FontsView {
    pub fn open_path(&self, path: PathBuf) {
        *self.core.incoming.borrow_mut() = Some(Incoming::Path(path));
        if self.core.receiver.borrow().is_none() {
            self.core.start(Action::OpenDocument);
        }
    }
    pub fn open_delegated(&self, document: document::OpenedDocument) {
        *self.core.incoming.borrow_mut() = Some(Incoming::Delegated(document));
        if self.core.receiver.borrow().is_none() {
            self.core.start(Action::OpenDocument);
        }
    }
    pub fn open_error(&self, message: String) {
        self.core
            .alert
            .present_error(self.core.text("The font could not be opened.", "フォントを開けませんでした。"), message);
    }
    pub fn window_title(&self) -> &'static str {
        self.core.text("Fonts", "フォント")
    }

    pub fn new() -> Self {
        let view = Self::with_model(Model::new(), Locations::current(), Language::current());
        let pending = view.core.pending.clone();
        *view.core.panel.borrow_mut() = Some(OpenPanel::new(
            OpenPanelOptions {
                title: view.core.text("Install Font", "フォントをインストール").into(),
                allowed_content_types: ["font/ttf", "font/otf", "font/collection"]
                    .into_iter()
                    .map(|s| ContentType::parse(s).unwrap())
                    .collect(),
                ..Default::default()
            },
            move |path| {
                pending.set(Some(Action::InstallPath(path.to_owned())));
                Ok(())
            },
        ));
        view.core.start(Action::Refresh);
        view
    }
    fn with_model(model: Model, locations: Locations, language: Language) -> Self {
        let specimen = TextFieldInteractionState::new();
        specimen.set_value(language.text(ENGLISH, JAPANESE));
        Self {
            core: Rc::new(Core {
                language,
                model: RefCell::new(model),
                locations,
                pending: Rc::new(Cell::new(None)),
                buttons: RefCell::new(BTreeMap::new()),
                search: TextFieldInteractionState::new(),
                specimen,
                size: State::new(ui_size::INITIAL_SIZE),
                filter_selection: State::new(0),
                filter_interaction: SegmentedControlInteractionState::new(),
                size_interaction: SliderInteractionState::new(),
                list_scroll: ScrollState::new(),
                detail_scroll: ScrollState::new(),
                styles_scroll: ScrollState::new(),
                last_query: RefCell::new(String::new()),
                receiver: RefCell::new(None),
                removal: RefCell::new(None),
                panel: RefCell::new(None),
                alert: Alert::new(),
                incoming: RefCell::new(None),
                preview: RefCell::new(None),
                toolbar: ActionToolbarState::new(),
            }),
        }
    }
    fn toolbar(&self, compact_detail: bool) -> ActionToolbar<Action> {
        let busy = self.core.model.borrow().loading;
        let mut toolbar = ActionToolbar::new(self.core.toolbar.clone());
        if compact_detail {
            toolbar = toolbar.leading(
                Action::Back,
                self.core
                    .button(self.window_title(), Action::Back)
                    .leading_symbol(SymbolName::ChevronLeft),
            );
        } else {
            toolbar = toolbar.title(self.window_title());
        }
        toolbar
            .trailing(
                Action::Install,
                self.core
                    .button(self.core.text("Install Font…", "フォントをインストール…"), Action::Install)
                    .leading_symbol(SymbolName::Plus)
                    .enabled(!busy && self.core.locations.user.is_some()),
            )
            .trailing(
                Action::Refresh,
                self.core
                    .button("", Action::Refresh)
                    .leading_symbol(SymbolName::Refresh)
                    .accessibility_label(self.core.text("Refresh font library", "フォントライブラリを再読み込み"))
                    .enabled(!busy),
            )
    }
    fn search(&self) -> TextField {
        TextField::with_interaction(self.core.search.clone())
            .placeholder(self.core.text("Search fonts", "フォントを検索"))
            .leading_symbol(SymbolName::Search)
            .enabled(true)
    }
    fn filters(&self) -> SegmentedControl {
        let pending = self.core.pending.clone();
        SegmentedControl::with_interaction(
            self.core.filter_selection.binding(),
            self.core.filter_interaction.clone(),
        )
        .item(0, self.core.text("All", "すべて"))
        .item(1, self.core.text("User", "ユーザー"))
        .item(2, self.core.text("System", "システム"))
        .accessibility_label(self.core.text("Font collection", "フォントコレクション"))
        .on_change(move |value| {
            pending.set(Some(Action::Filter(match value {
                1 => Filter::User,
                2 => Filter::System,
                _ => Filter::All,
            })))
        })
    }
    fn sidebar(&self, viewport: Rect) -> Scroll {
        Scroll::new(self.core.list_scroll.clone()).content(FamilyList {
            core: self.core.clone(),
            viewport,
        })
    }
    fn detail(&self) -> Scroll {
        Scroll::new(self.core.detail_scroll.clone()).content(Detail(self.core.clone()))
    }
    fn confirmation(&self) -> Dialog<VStack> {
        let file = self.core.removal.borrow();
        let file = file.as_ref().unwrap();
        let name = file
            .faces
            .first()
            .map(|face| face.family.as_str())
            .unwrap_or(self.core.text("this font", "このフォント"));
        let short_name = name.chars().take(40).collect::<String>();
        let short_name = if name.chars().count() > 40 {
            format!("{short_name}…")
        } else {
            short_name
        };
        let count = file.faces.len();
        let description = match self.core.language {
            Language::English => {
                let noun = if count == 1 { "typeface" } else { "typefaces" };
                format!("“{short_name}” will be removed from your fonts. This file contains {count} {noun}. System fonts are kept.")
            }
            Language::Japanese => format!("「{short_name}」を削除します。このファイルには{count}種類の書体が含まれます。システムフォントは保持されます。"),
        };
        Dialog::new().accessibility_label(self.core.text("Remove font file", "フォントファイルを削除")).content(VStack::new().alignment(StackAlignment::Stretch).gap(StackGap::Medium)
            .child(Text::styled(self.core.text("Remove Font?", "フォントを削除しますか？"),TextRole::TitleSmall))
            .child(Text::body(description))
            .child(HStack::new().alignment(StackAlignment::Center).gap(StackGap::Small)
                .child(self.core.button(self.core.text("Cancel", "キャンセル"),Action::CancelRemove).style(ButtonStyle::Standard))
                .child(self.core.button(self.core.text("Remove Font", "フォントを削除"),Action::ConfirmRemove).style(ButtonStyle::Danger))))
    }
}
impl FontsView {
    fn paint_content(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.core.apply();
        self.core.poll();
        let model = self.core.model.borrow();
        let f = Frames::new(b, model.detail_open, c.theme);
        if model.loading {
            c.request_redraw_in_at(b, Instant::now() + Duration::from_millis(80));
        }
        fill(b, c.theme.colors.background, c);
        let compact = b.size.width < c.theme.layout.content_max_width && model.detail_open;
        Toolbar::new(self.toolbar(compact)).paint(f.toolbar, c);
        if b.size.width >= c.theme.layout.content_max_width {
            split(FontsSidebar(self.clone()), self.detail(), c.theme).paint(f.body, c);
        } else if let Some(sidebar) = f.sidebar {
            Surface::sidebar()
                .content(FontsSidebar(self.clone()))
                .paint(sidebar, c);
        } else if let Some(detail) = f.detail {
            Surface::pane().content(self.detail()).paint(detail, c);
        }
        fill(f.footer, c.theme.colors.surface_subtle, c);
        let families = model.families.len();
        let files = model.catalogue.files.len();
        let status = if model.loading {
            self.core.text("Reading fonts…", "フォントを読み込み中…").into()
        } else if self.core.locations.user.is_none() {
            self.core.text("Read-only library · User font storage is unavailable.", "読み取り専用 · ユーザーフォントの保存先を利用できません。").into()
        } else if !model.notice.is_empty() {
            model.notice.clone()
        } else {
            match (self.core.language, model.catalogue.warnings.is_empty()) {
                (Language::English, true) => format!("{families} families · {files} font files"),
                (Language::English, false) => format!("{families} families · Some font files could not be read."),
                (Language::Japanese, true) => format!("{families}ファミリー · {files}ファイル"),
                (Language::Japanese, false) => format!("{families}ファミリー · 一部のフォントを読み込めませんでした。"),
            }
        };
        Padding::symmetric(c.theme.spacing.medium, 0.0)
            .content(
                HStack::new().child(
                    Text::caption(status)
                        .color(c.theme.colors.text_secondary)
                        .layout()
                        .flex_grow(1.0)
                        .flex_shrink(1.0),
                ),
            )
            .paint(f.footer, c);
        drop(model);
        if self.core.removal.borrow().is_some() {
            fill(b, c.theme.shell.scrim, c);
            let width = (b.size.width - UiSpacing::DEFAULT.double_extra_large).clamp(0.0, ui_size::DIALOG_WIDTH);
            self.confirmation().paint(
                rect(
                    b.origin.x + (b.size.width - width) * 0.5,
                    b.origin.y + (b.size.height - ui_size::DIALOG_HEIGHT).max(0.0) * 0.5,
                    width,
                    ui_size::DIALOG_HEIGHT.min(b.size.height),
                ),
                c,
            );
        }
        if let Some(panel) = self.core.panel.borrow().as_ref() {
            panel.paint(b, c);
        }
    }
    fn handle_content_event(
        &self,
        b: Rect,
        e: &ViewEvent,
        c: &mut EventContext<'_>,
    ) -> EventResult {
        if let Some(panel) = self.core.panel.borrow().as_ref() {
            if panel.is_visible() {
                let result = panel.handle_event(b, e, c);
                if self.core.apply() {
                    c.request_redraw_in(b);
                }
                return result;
            }
        }
        if self.core.removal.borrow().is_some() {
            let modal = rect(
                b.origin.x + (b.size.width - (b.size.width - UiSpacing::DEFAULT.double_extra_large).min(ui_size::DIALOG_WIDTH)) * 0.5,
                b.origin.y + (b.size.height - ui_size::DIALOG_HEIGHT).max(0.0) * 0.5,
                (b.size.width - UiSpacing::DEFAULT.double_extra_large).min(ui_size::DIALOG_WIDTH),
                ui_size::DIALOG_HEIGHT.min(b.size.height),
            );
            if matches!(
                e,
                ViewEvent::KeyPressed {
                    key: appcore::viewkit::platform::Key::Escape,
                    ..
                }
            ) {
                self.core.pending.set(Some(Action::CancelRemove));
            }
            let _ = self.confirmation().handle_event(modal, e, c);
            if self.core.apply() {
                c.request_redraw_in(b);
            }
            return EventResult::Consumed;
        }
        let f = Frames::new(b, self.core.model.borrow().detail_open, c.theme());
        let mut result = Toolbar::new(
            self.toolbar(b.size.width < c.theme().layout.content_max_width && self.core.model.borrow().detail_open),
        )
        .handle_event(f.toolbar, e, c);
        if b.size.width >= c.theme().layout.content_max_width {
            result = result.merge(
                split(FontsSidebar(self.clone()), self.detail(), c.theme())
                    .handle_event(f.body, e, c),
            );
        } else if let Some(sidebar) = f.sidebar {
            result = result.merge(
                Surface::sidebar()
                    .content(FontsSidebar(self.clone()))
                    .handle_event(sidebar, e, c),
            );
        } else if let Some(detail) = f.detail {
            result = result.merge(
                Surface::pane()
                    .content(self.detail())
                    .handle_event(detail, e, c),
            );
        }
        if result == EventResult::Ignored
            && b.size.width < ui_size::SPLIT_WIDTH
            && matches!(
                e,
                ViewEvent::KeyPressed {
                    key: appcore::viewkit::platform::Key::Escape,
                    ..
                }
            )
        {
            self.core.pending.set(Some(Action::Back));
        }
        if self.core.apply() {
            c.request_redraw_in(b);
            EventResult::Consumed
        } else {
            result
        }
    }
}
impl View for FontsView {
    fn measure(&self, c: Constraints, _: &mut MeasureContext<'_>) -> Size {
        c.constrain(c.maximum)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        Surface::app().paint_content(b, c, |c| self.paint_content(b, c));
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        Surface::app().handle_content_event(b, e, c, |e, c| self.handle_content_event(b, e, c))
    }
}

// The list needs its actual scroll viewport for bounded row painting. The
// standard split supplies these bounds, including after a window resize.
struct FontsSidebar(FontsView);
impl View for FontsSidebar {
    fn measure(&self, c: Constraints, _: &mut MeasureContext<'_>) -> Size {
        c.constrain(c.maximum)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        let frames = SidebarFrames::new(b, c.theme);
        self.0.search().paint(frames.search, c);
        self.0.filters().paint(frames.filters, c);
        self.0.sidebar(frames.list).paint(frames.list, c);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        let frames = SidebarFrames::new(b, c.theme());
        self.0
            .search()
            .handle_event(frames.search, e, c)
            .merge(self.0.filters().handle_event(frames.filters, e, c))
            .merge(self.0.sidebar(frames.list).handle_event(frames.list, e, c))
    }
}

struct FamilyList {
    core: Rc<Core>,
    viewport: Rect,
}
impl FamilyList {
    fn entries(&self) -> Vec<usize> {
        self.core.model.borrow().visible(&self.core.search.value())
    }
    fn row(&self, index: usize, position: usize, count: usize) -> ListRow {
        let model = self.core.model.borrow();
        let family = &model.families[index];
        let selected = model.selected.as_ref() == Some(&family.name);
        let action = Action::Family(family.name.clone());
        let interaction = self
            .core
            .buttons
            .borrow_mut()
            .entry(action.clone())
            .or_default()
            .clone();
        let pending = self.core.pending.clone();
        let styles = family.faces.len();
        let description = match (self.core.language, styles) {
            (Language::English, 1) => "1 style".into(),
            (Language::English, _) => format!("{styles} styles"),
            (Language::Japanese, _) => format!("{styles}スタイル"),
        };
        ListRow::with_interaction(interaction, &family.name)
            .subtitle(description)
            .single_line(true)
            .selected(selected)
            .adjacent_rows(position > 0, position + 1 < count)
            .on_select(move || pending.set(Some(action.clone())))
    }

    fn row_stride(width: f32, context: &mut MeasureContext<'_>) -> f32 {
        let theme = context.theme;
        let label_width = (width - 2.0 * theme.spacing.small).max(0.0);
        // Single-line titles and subtitles share an intrinsic height across the list.
        let prototype = ListRow::new("M").subtitle("M").single_line(true);
        let row = prototype.measure(
            Constraints::loose(Size::new(label_width, f32::INFINITY)),
            context,
        );
        (row.height + theme.spacing.extra_small * 0.5).max(theme.layout.settings_row_height)
    }

    fn row_bounds(bounds: Rect, index: usize, stride: f32, theme: &Theme) -> Rect {
        rect(
            bounds.origin.x + theme.spacing.small,
            bounds.origin.y + index as f32 * stride,
            (bounds.size.width - theme.spacing.small * 2.0).max(0.0),
            stride - theme.spacing.extra_small * 0.5,
        )
    }
}
impl View for FamilyList {
    fn measure(&self, c: Constraints, context: &mut MeasureContext<'_>) -> Size {
        c.constrain(Size::new(
            c.maximum.width,
            self.entries().len().max(1) as f32 * Self::row_stride(c.maximum.width, context),
        ))
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        let entries = self.entries();
        if entries.is_empty() {
            Text::body(if self.core.model.borrow().loading {
                self.core.text("Reading fonts…", "フォントを読み込み中…")
            } else {
                self.core.text("No fonts match. Try another search or collection.", "一致するフォントがありません。検索語やコレクションを変えてください。")
            })
            .color(c.theme.colors.text_secondary)
            .paint(
                rect(
                    b.origin.x + UiSpacing::DEFAULT.large,
                    b.origin.y + UiSpacing::DEFAULT.medium,
                    b.size.width - UiSpacing::DEFAULT.double_extra_large,
                    ui_size::HEADING_HEIGHT,
                ),
                c,
            );
        }
        let stride = Self::row_stride(
            b.size.width,
            &mut MeasureContext {
                theme: c.theme,
                typography: c.typography,
                text_measurer: c.text_measurer,
            },
        );
        for (row, index) in entries.iter().enumerate() {
            let bounds = Self::row_bounds(b, row, stride, c.theme);
            if bounds.intersection(self.viewport).is_some() {
                self.row(*index, row, entries.len()).paint(bounds, c);
            }
        }
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        let mut result = EventResult::Ignored;
        let entries = self.entries();
        let stride = Self::row_stride(b.size.width, &mut c.measure_context());
        for (row, index) in entries.iter().enumerate() {
            let bounds = Self::row_bounds(b, row, stride, c.theme());
            if bounds.intersection(self.viewport).is_some() {
                result = result.merge(
                    self.row(*index, row, entries.len())
                        .handle_event(bounds, e, c),
                );
            }
        }
        result
    }
}
struct Detail(Rc<Core>);
fn info(label: &str, value: impl Into<String>, theme: &Theme) -> HStack {
    HStack::new()
        .alignment(StackAlignment::Center)
        .gap(StackGap::Medium)
        .child(
            Text::caption(label)
                .color(theme.colors.text_secondary)
                .layout()
                .width(theme.layout.compact_form_control_width)
                .flex_shrink(0.0),
        )
        .child(Text::body(value.into()).layout().flex_grow(1.0))
}
impl Detail {
    fn content(&self, theme: &Theme) -> ContentArea<VStack> {
        let model = self.0.model.borrow();
        let mut stack = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::Medium);
        let Some((file, face)) = model.selected_face() else {
            return ContentArea::pane(
                stack
                    .child(Text::styled(
                        if model.loading {
                            self.0.text("Reading font library…", "フォントライブラリを読み込み中…")
                        } else {
                            self.0.text("Select a font", "フォントを選択")
                        },
                        TextRole::TitleSmall,
                    ))
                    .child(Text::body(
                        self.0.text("Browse your font families or install a TrueType or OpenType font file.", "フォントを選ぶか、TrueTypeまたはOpenTypeファイルをインストールしてください。"),
                    )),
            );
        };
        let preview = self.0.preview.borrow();
        let opened = preview
            .as_ref()
            .filter(|preview| preview.file.path == file.path);
        let installed = model
            .catalogue
            .files
            .iter()
            .find(|other| other.path != file.path && other.digest == file.digest);
        let filename = opened
            .map(|preview| &preview.source)
            .unwrap_or(&file.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let filename = filename.strip_suffix(".disabled").unwrap_or(&filename);
        stack = stack
            .child(Text::styled(&face.family, TextRole::TitleMedium))
            .child(
                Text::caption(format!(
                    "{} · {}",
                    face.style,
                    if opened.is_some() {
                        self.0.text("Opened file", "開いたファイル")
                    } else {
                        self.0.scope_label(file.scope)
                    }
                ))
                .color(theme.colors.text_secondary),
            );
        if let Some(preview) = opened {
            stack = stack
                .child(
                    Text::caption(preview.source.to_string_lossy().into_owned())
                        .color(theme.colors.text_secondary),
                )
                .child(
                    self.0
                        .button(
                            if let Some(installed) = installed {
                                if installed.enabled {
                                    self.0.text("Installed", "インストール済み")
                                } else {
                                    self.0.text("Installed · Disabled", "インストール済み · 無効")
                                }
                            } else {
                                self.0.text("Install", "インストール")
                            },
                            Action::InstallPreview,
                        )
                        .style(ButtonStyle::Primary)
                        .enabled(
                            installed.is_none()
                                && !model.loading
                                && self.0.locations.user.is_some(),
                        ),
                );
        }
        if let Some(family) = model
            .families
            .iter()
            .find(|family| Some(&family.name) == model.selected.as_ref())
        {
            let mut styles = HStack::new().gap(StackGap::Small);
            for key in &family.faces {
                if let Some((font, face)) = model.resolve(key) {
                    if model.filter == Filter::User && font.scope != fonts::Scope::User
                        || model.filter == Filter::System && font.scope == fonts::Scope::User
                    {
                        continue;
                    }
                    let mut button = self
                        .0
                        .button(
                            format!(
                                "{} · {}",
                                face.style,
                                if preview
                                    .as_ref()
                                    .is_some_and(|preview| preview.file.path == font.path)
                                {
                                    self.0.text("Opened file", "開いたファイル")
                                } else {
                                    self.0.scope_label(font.scope)
                                }
                            ),
                            Action::Face(key.clone()),
                        )
                        .accessibility_selected(model.face.as_ref() == Some(key));
                    if model.face.as_ref() == Some(key) {
                        button = button.style(ButtonStyle::Standard);
                    }
                    styles =
                        styles.child(button.layout().flex_shrink(0.0));
                }
            }
            stack = stack.child(
                Scroll::new(self.0.styles_scroll.clone())
                    .axis(ScrollAxis::Horizontal)
                    .content(styles)
                    .layout()
                    .height(theme.controls.height + theme.spacing.small * 2.0),
            );
        }
        stack = stack.child(
            TextField::with_interaction(self.0.specimen.clone())
                .placeholder(self.0.text("Type your preview text", "プレビューするテキストを入力"))
                .layout()
                .height(theme.controls.height),
        );
        stack = stack.child(
            HStack::new()
                .alignment(StackAlignment::Center)
                .gap(StackGap::Small)
                .child(self.0.button(self.0.text("English", "英語"), Action::English))
                .child(self.0.button(self.0.text("Japanese", "日本語"), Action::Japanese))
                .child(
                    Text::caption(format!("{:.0} px", self.0.size.get()))
                        .layout()
                        .width(theme.controls.touch_height),
                )
                .child(
                    Slider::with_interaction(
                        self.0.size.binding(),
                        self.0.size_interaction.clone(),
                    )
                    .range(ui_size::MIN_SIZE..=ui_size::MAX_SIZE)
                    .step(1.0)
                    .layout()
                    .flex_grow(1.0),
                ),
        );
        let text = self.0.specimen.value();
        let text = if text.is_empty() {
            self.0.text(ENGLISH, JAPANESE).into()
        } else {
            text
        };
        let size = self.0.size.get();
        stack = stack.child(Specimen(
            Text::body(text)
                .font_family(file.preview_family(face.index))
                .font_size(size)
                .line_height(size * 1.4)
                .weight(face.weight),
        ));
        if !face.japanese {
            stack = stack.child(
                Text::caption(self.0.text("Missing characters may use fallback fonts.", "未収録の文字には代替フォントが使われることがあります。"))
                    .color(theme.colors.text_secondary),
            );
        }
        if file.scope == fonts::Scope::User
            && model
                .catalogue
                .files
                .iter()
                .filter(|font| font.scope != fonts::Scope::User)
                .any(|font| font.faces.iter().any(|other| other.family == face.family))
        {
            stack=stack.child(Text::caption(self.0.text("A system font shares this family name. The OS interface keeps its system font.", "同じファミリー名のシステムフォントがあります。システム画面のフォントは変わりません。")).color(theme.colors.text_secondary));
        }
        if !file.enabled && opened.is_none() {
            stack = stack.child(
                Text::caption(self.0.text("Disabled · Preview only; unavailable to normal font selection.", "無効 · プレビュー専用です。ほかのアプリでは選択できません。"))
                    .color(theme.colors.text_secondary),
            );
        }
        stack = stack
            .child(Divider::new())
            .child(info(self.0.text("Full name", "正式名"), &face.full_name, theme))
            .child(info(
                self.0.text("Collection", "コレクション"),
                if opened.is_some() {
                    self.0.text("Opened file", "開いたファイル")
                } else {
                    self.0.scope_label(file.scope)
                },
                theme,
            ))
            .child(info(
                self.0.text("Typeface", "書体"),
                if face.variable {
                    self.0.text("Variable", "可変")
                } else if face.monospaced {
                    self.0.text("Monospaced", "等幅")
                } else {
                    self.0.text("Proportional", "プロポーショナル")
                },
                theme,
            ))
            .child(info(self.0.text("Glyphs", "グリフ数"), face.glyphs.to_string(), theme))
            .child(info(
                self.0.text("Format", "形式"),
                if filename.ends_with(".ttc") || filename.ends_with(".otc") {
                    self.0.text("Font collection", "フォントコレクション")
                } else if filename.ends_with(".otf") {
                    "OpenType"
                } else {
                    "TrueType"
                },
                theme,
            ))
            .child(info(
                self.0.text("File size", "ファイルサイズ"),
                format!("{:.1} MiB", file.bytes as f64 / (1024.0 * 1024.0)),
                theme,
            ));

        if file.managed {
            stack = stack.child(
                HStack::new()
                    .gap(StackGap::Small)
                    .child(
                        self.0
                            .button(
                                if file.enabled {
                                    self.0.text("Disable Font", "フォントを無効化")
                                } else {
                                    self.0.text("Enable Font", "フォントを有効化")
                                },
                                Action::Toggle,
                            )
                            .style(ButtonStyle::Standard)
                            .enabled(!model.loading),
                    )
                    .child(
                        self.0
                            .button(self.0.text("Remove Font…", "フォントを削除…"), Action::AskRemove)
                            .enabled(!model.loading),
                    ),
            );
        } else if opened.is_none() {
            stack = stack.child(
                Text::caption(if file.scope == fonts::Scope::User {
                    self.0.text("Externally managed font. Import it to manage a copy in Fonts.", "外部で管理されているフォントです。ここで管理するにはコピーをインポートしてください。")
                } else {
                    self.0.text("System and shared font files are protected.", "システムフォントと共有フォントは保護されています。")
                })
                .color(theme.colors.text_secondary),
            );
        }
        ContentArea::pane(stack)
    }
}
impl View for Detail {
    fn measure(&self, c: Constraints, context: &mut MeasureContext<'_>) -> Size {
        self.content(context.theme).measure(c, context)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.content(c.theme).paint(b, c);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        self.content(c.theme()).handle_event(b, e, c)
    }
}

struct Specimen(Text);
impl View for Specimen {
    fn measure(&self, c: Constraints, context: &mut MeasureContext<'_>) -> Size {
        let size = self.0.measure(c, context);
        c.constrain(Size::new(size.width, size.height.max(ui_size::SAMPLE_HEIGHT)))
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.0.paint(b, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;
    use appcore::viewkit::draw_command::{DisplayList, DrawCommand};
    use appcore::viewkit::typography::{TextMeasurer, Typography};
    fn fixture() -> FontsView {
        fixture_with_language(Language::English)
    }

    fn fixture_with_language(language: Language) -> FontsView {
        let root = PathBuf::from(
            std::env::var_os("MOCHIOS_PREVIEW_FONTS_SYSTEM").expect("test font directory"),
        );
        let locations = Locations {
            system: vec![root],
            shared: vec![],
            user: None,
        };
        let mut model = Model::new();
        model.update(fonts::catalogue(&locations), "Inter", None);
        FontsView::with_model(model, locations, language)
    }
    #[test]
    fn system_language_drives_compact_and_split_fonts_ui_without_changing_font_names() {
        for (language, title, search, filter, detail_label, sample) in [
            (Language::English, "Fonts", "Search fonts", "All", "Full name", ENGLISH),
            (Language::Japanese, "フォント", "フォントを検索", "すべて", "正式名", JAPANESE),
        ] {
            let view = fixture_with_language(language);
            assert_eq!(view.window_title(), title);
            assert_eq!(view.core.specimen.value(), sample);
            let family = view.core.model.borrow().selected_face().unwrap().1.family.clone();
            for theme in [&Theme::LIGHT, &Theme::DARK] {
                for width in [520.0, 1000.0] {
                    let bounds = rect(0.0, 0.0, width, 880.0);
                    let mut list = DisplayList::new();
                    let mut measurer = TextMeasurer::new();
                    view.core.model.borrow_mut().detail_open = false;
                    view.paint(bounds, &mut PaintContext::new(
                        &mut list, theme, &Typography::DEFAULT, &mut measurer,
                    ));
                    for label in [title, search, filter, family.as_str()] {
                        assert!(has_drawn_label(&list, label), "{language:?}, {width}: {label}");
                    }
                    let mut list = DisplayList::new();
                    view.core.model.borrow_mut().detail_open = true;
                    Detail(view.core.clone()).paint(bounds, &mut PaintContext::new(
                        &mut list, theme, &Typography::DEFAULT, &mut measurer,
                    ));
                    for label in [detail_label, family.as_str(), sample] {
                        assert!(has_drawn_label(&list, label), "{language:?}, {width}: {label}");
                    }
                }
            }
        }
    }

    fn has_drawn_label(list: &DisplayList, label: &str) -> bool {
        list.commands().iter().any(|command| matches!(command,
            DrawCommand::DrawText { command } if command.text == label))
    }

    #[test]
    fn file_open_previews_before_installing_and_reports_existing_fonts() {
        let source = fixture().core.model.borrow().catalogue.files[0]
            .path
            .clone();
        let root = std::env::temp_dir().join(format!("fonts-document-ui-{}", std::process::id()));
        assert!(!root.exists());
        let locations = Locations {
            system: vec![],
            shared: vec![],
            user: Some(root.clone()),
        };
        let view = FontsView::with_model(Model::new(), locations, Language::English);
        fn settle(view: &FontsView) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                view.core.poll();
                if view.core.receiver.borrow().is_none() && view.core.incoming.borrow().is_none() {
                    break;
                }
                assert!(Instant::now() < deadline, "font worker did not finish");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn has_label(view: &FontsView, label: &str) -> bool {
            let mut list = DisplayList::new();
            let mut measurer = TextMeasurer::new();
            Detail(view.core.clone()).paint(
                rect(0.0, 0.0, 720.0, 900.0),
                &mut PaintContext::new(
                    &mut list,
                    &Theme::LIGHT,
                    &Typography::DEFAULT,
                    &mut measurer,
                ),
            );
            list.commands().iter().any(|command| matches!(command, DrawCommand::DrawText { command } if command.text == label))
        }
        view.core.start(Action::Refresh);
        view.open_path(source.clone());
        settle(&view);
        assert!(
            view.core.preview.borrow().is_some(),
            "{}",
            view.core.model.borrow().notice
        );
        assert!(has_label(&view, "Install"));
        assert!(fonts::catalogue(&view.core.locations).files.is_empty());
        let stage = view
            .core
            .preview
            .borrow()
            .as_ref()
            .unwrap()
            .file
            .path
            .clone();
        view.core.pending.set(Some(Action::InstallPreview));
        view.core.apply();
        settle(&view);
        assert!(view.core.preview.borrow().is_none());
        assert!(!stage.exists());
        assert!(view.core.model.borrow().selected_face().unwrap().0.managed);
        assert_eq!(fonts::catalogue(&view.core.locations).files.len(), 1);
        view.open_path(source.clone());
        settle(&view);
        assert!(has_label(&view, "Installed"));
        let file = fonts::catalogue(&view.core.locations).files.remove(0);
        fonts::set_enabled(&view.core.locations, &file, false).unwrap();
        view.open_path(source);
        settle(&view);
        assert!(has_label(&view, "Installed · Disabled"));
        assert_eq!(fonts::catalogue(&view.core.locations).files.len(), 1);
        drop(view);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn virtualized_font_rows_join_using_filtered_logical_neighbors() {
        let view = fixture();
        {
            let mut model = view.core.model.borrow_mut();
            let family = model.families[0].clone();
            model.families = ["Alpha", "Beta", "Gamma", "Omega"]
                .into_iter()
                .map(|name| model::Family {
                    name: name.into(),
                    faces: family.faces.clone(),
                })
                .collect();
        }
        for theme in [Theme::LIGHT, Theme::DARK] {
            // Only two middle rows intersect the viewport. They must not acquire
            // the first/last corners just because the outer rows are offscreen.
            let mut measurer = TextMeasurer::new();
            let stride = FamilyList::row_stride(300.0, &mut MeasureContext {
                theme: &theme,
                typography: &theme.typography,
                text_measurer: &mut measurer,
            });
            let family_list = FamilyList {
                core: view.core.clone(),
                viewport: rect(0.0, stride + 1.0, 300.0, stride * 2.0 - 2.0),
            };
            let mut commands = DisplayList::new();
            family_list.paint(
                rect(0.0, 0.0, 300.0, stride * 4.0),
                &mut PaintContext::new(&mut commands, &theme, &theme.typography, &mut measurer),
            );
            let clips: Vec<_> = commands
                .commands()
                .iter()
                .filter_map(|command| match command {
                    DrawCommand::PushRoundedCornersClip { rect, radii } => Some((*rect, *radii)),
                    _ => None,
                })
                .collect();
            assert_eq!(clips.len(), 2);
            assert!(clips.iter().all(|(_, radii)| *radii == [0.0; 4]));
            assert_eq!(
                clips[0].0.origin.y + clips[0].0.size.height + 2.0,
                clips[1].0.origin.y
            );
        }
        view.core.search.set_value("Beta");
        let family_list = FamilyList {
            core: view.core.clone(),
            viewport: rect(0.0, 0.0, 300.0, ROW),
        };
        let entries = family_list.entries();
        assert_eq!(entries.len(), 1);
        // Reconstructed rows use the same retained interaction state and dispatch
        // the filtered font selection through the standard ListRow component.
        let row = family_list.row(entries[0], 0, entries.len());
        let mut commands = DisplayList::new();
        let mut measurer = TextMeasurer::new();
        row.paint(
            rect(0.0, 0.0, 284.0, ROW),
            &mut PaintContext::new(
                &mut commands,
                &Theme::LIGHT,
                &Typography::DEFAULT,
                &mut measurer,
            ),
        );
        assert!(
            !commands
                .commands()
                .iter()
                .any(|command| matches!(command, DrawCommand::PushRoundedCornersClip { .. }))
        );
        let bounds = rect(0.0, 0.0, 284.0, ROW);
        let mut events = EventContext::new(&Theme::LIGHT, &Typography::DEFAULT, &mut measurer);
        row.handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position: Point::new(24.0, 24.0),
                button: appcore::viewkit::platform::PointerButton::Primary,
            },
            &mut events,
        );
        family_list.row(entries[0], 0, entries.len()).handle_event(
            bounds,
            &ViewEvent::PointerReleased {
                position: Point::new(24.0, 24.0),
                button: appcore::viewkit::platform::PointerButton::Primary,
            },
            &mut events,
        );
        assert_eq!(
            view.core.pending.take(),
            Some(Action::Family("Beta".into()))
        );
    }

    #[test]
    fn narrow_toolbar_keeps_refresh_available_through_the_native_overflow_menu() {
        let view = fixture();
        let theme = Theme::LIGHT;
        let bounds = rect(0.0, 0.0, 160.0, 680.0);
        let mut text = TextMeasurer::new();
        let more = view
            .toolbar(false)
            .action_bounds(
                &Action::Refresh,
                Frames::new(bounds, false, &theme).toolbar,
                &mut MeasureContext {
                    theme: &theme,
                    typography: &theme.typography,
                    text_measurer: &mut text,
                },
            )
            .unwrap();
        let position = Point::new(
            more.origin.x + more.size.width / 2.0,
            more.origin.y + more.size.height / 2.0,
        );
        let mut events = EventContext::new(&theme, &theme.typography, &mut text);
        view.handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position,
                button: appcore::viewkit::platform::PointerButton::Primary,
            },
            &mut events,
        );
        view.handle_event(
            bounds,
            &ViewEvent::PointerReleased {
                position,
                button: appcore::viewkit::platform::PointerButton::Primary,
            },
            &mut events,
        );
        let menu = events
            .take_context_menu_request()
            .expect("native overflow menu");
        assert!(
            menu.items
                .iter()
                .any(|item| item.label == "Install Font…" && !item.enabled)
        );
        let refresh = menu
            .items
            .iter()
            .find(|item| item.label == "Refresh font library")
            .unwrap();
        view.handle_event(
            bounds,
            &ViewEvent::ContextMenuResult {
                request_id: menu.request_id,
                command_id: Some(refresh.command_id),
            },
            &mut events,
        );
        assert!(view.core.receiver.borrow().is_some());
        let deadline = Instant::now() + Duration::from_secs(10);
        while view.core.receiver.borrow().is_some() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
            view.core.poll();
        }
        assert!(!view.core.model.borrow().loading);
    }

    #[test]
    fn compact_and_wide_layouts_reserve_toolbar_and_footer() {
        for width in [320.0, 719.0, 720.0, 1000.0] {
            for detail in [false, true] {
                let b = rect(12.0, 20.0, width, 600.0);
                let f = Frames::new(b, detail, &Theme::LIGHT);
                for body in [f.sidebar, f.detail].into_iter().flatten() {
                    assert!(body.origin.y >= f.toolbar.origin.y + f.toolbar.size.height);
                    assert!(body.origin.y + body.size.height <= f.footer.origin.y);
                    assert!(body.origin.x + body.size.width <= b.origin.x + width);
                }
                assert_eq!(f.sidebar.is_some(), width >= 720.0 || !detail);
                assert_eq!(f.detail.is_some(), width >= 720.0 || detail);
            }
        }
    }
    #[test]
    fn native_components_paint_both_themes_and_emit_exact_font_references() {
        let view = fixture();
        for theme in [Theme::LIGHT, Theme::DARK] {
            for width in [360.0, 1000.0] {
                view.core.model.borrow_mut().detail_open = true;
                let mut list = DisplayList::new();
                let mut measurer = TextMeasurer::new();
                view.paint(
                    rect(0.0, 0.0, width, 680.0),
                    &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut measurer),
                );
                assert!(list.commands().iter().any(|command|matches!(command,DrawCommand::DrawText{command} if command.font_family.starts_with("mochi-font:") && command.text==ENGLISH)));
                let detail = Frames::new(rect(0.0, 0.0, width, 680.0), true, &theme)
                    .detail
                    .unwrap();
                let expected = if width >= 720.0 {
                    [theme.radius.extra_large, 0.0, 0.0, theme.radius.extra_large]
                } else {
                    [0.0; 4]
                };
                assert_eq!(
                    list.commands().iter().find_map(|command| match command {
                        DrawCommand::PushRoundedCornersClip { rect, radii } if *rect == detail =>
                            Some(*radii),
                        _ => None,
                    }),
                    expected
                        .iter()
                        .any(|radius| *radius > 0.0)
                        .then_some(expected)
                );

                assert!(!list.commands().iter().any(|command|matches!(command,DrawCommand::DrawText{command} if command.text=="Remove Font…")));
            }
        }
    }
    #[test]
    fn search_scope_and_escape_keep_protected_fonts_safe() {
        let view = fixture();
        let initial = view.core.model.borrow().catalogue.files.len();
        view.core.search.set_value("not a real font family");
        view.core.apply();
        assert!(view.core.model.borrow().face.is_none());
        view.core.search.set_value("");
        view.core.pending.set(Some(Action::Filter(Filter::All)));
        view.core.apply();
        assert!(view.core.model.borrow().face.is_some());
        view.core.pending.set(Some(Action::AskRemove));
        view.core.apply();
        assert!(view.core.removal.borrow().is_none());
        assert_eq!(view.core.model.borrow().catalogue.files.len(), initial);
        view.core.pending.set(Some(Action::Japanese));
        view.core.apply();
        assert_eq!(view.core.specimen.value(), JAPANESE);
    }
    #[test]
    fn removal_requires_confirmation_and_escape_never_starts_a_worker() {
        let view = fixture();
        let mut catalogue = view.core.model.borrow().catalogue.clone();
        for file in &mut catalogue.files {
            file.scope = fonts::Scope::User;
            file.managed = true;
        }
        view.core.model.borrow_mut().update(catalogue, "", None);
        let count = view.core.model.borrow().catalogue.files.len();
        view.core.pending.set(Some(Action::AskRemove));
        view.core.apply();
        assert!(view.core.removal.borrow().is_some());
        assert!(view.core.receiver.borrow().is_none());
        let theme = Theme::LIGHT;
        let mut measurer = TextMeasurer::new();
        let mut context = EventContext::new(&theme, &theme.typography, &mut measurer);
        view.handle_event(
            rect(0.0, 0.0, 1000.0, 680.0),
            &ViewEvent::KeyPressed {
                key: appcore::viewkit::platform::Key::Escape,
                modifiers: Default::default(),
            },
            &mut context,
        );
        assert!(view.core.removal.borrow().is_none());
        assert!(view.core.receiver.borrow().is_none());
        assert_eq!(view.core.model.borrow().catalogue.files.len(), count);
    }
    #[test]
    fn pane_content_and_sidebar_geometry_follow_shared_theme_metrics() {
        let mut theme = Theme::LIGHT;
        theme.layout.top_bar_height = 56.0;
        theme.layout.status_bar_height = 36.0;
        for width in [320.0, 1000.0] {
            let bounds = rect(10.0, 20.0, width, 600.0);
            let frames = Frames::new(bounds, false, &theme);
            assert_eq!(frames.toolbar.size.height, theme.layout.top_bar_height);
            assert_eq!(frames.footer.size.height, theme.layout.status_bar_height);
            let sidebar = frames.sidebar.unwrap();
            let controls = SidebarFrames::new(sidebar, &theme);
            assert_eq!(
                controls.search.origin.y,
                sidebar.origin.y + theme.spacing.medium
            );
            assert_eq!(controls.search.size.height, theme.controls.height);
            assert_eq!(
                controls.filters.size.height,
                theme.layout.segmented_control_height
            );
            assert_eq!(
                controls.list.origin.y,
                controls.filters.origin.y + controls.filters.size.height + theme.spacing.small
            );
            assert_eq!(
                controls.list.origin.y + controls.list.size.height,
                frames.footer.origin.y
            );
        }
        let view = fixture();
        let mut list = DisplayList::new();
        let mut text = TextMeasurer::new();
        let family = view
            .core
            .model
            .borrow()
            .selected_face()
            .unwrap()
            .1
            .family
            .clone();
        let bounds = rect(0.0, 0.0, 1000.0, 680.0);
        view.paint(
            bounds,
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text),
        );
        let detail = Frames::new(bounds, false, &theme).detail.unwrap();
        assert!(list.commands().iter().any(|command| matches!(command,
            DrawCommand::DrawText { command } if command.text == family
                && command.bounds.origin.x == detail.origin.x + theme.spacing.extra_large
                && command.bounds.origin.y == detail.origin.y + theme.spacing.extra_large
        )));
    }

    #[test]
    fn standard_split_uses_chrome_backdrop_and_one_clip_at_pane_junctions() {
        let view = fixture();
        let bounds = rect(0.0, 0.0, 1000.0, 680.0);
        for theme in [Theme::LIGHT, Theme::DARK] {
            let mut list = DisplayList::new();
            let mut nodes = Vec::new();
            let mut text = TextMeasurer::new();
            view.paint(
                bounds,
                &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                    .with_accessibility_nodes(&mut nodes),
            );
            assert!(nodes.iter().any(|n| n.role == AccessibilityRole::Toolbar));
            let detail = Frames::new(bounds, false, &theme).detail.unwrap();
            let clips: Vec<_> = list
                .commands()
                .iter()
                .enumerate()
                .filter_map(|(index, command)| match command {
                    DrawCommand::PushRoundedCornersClip { rect, radii } if *rect == detail => {
                        Some((index, *radii))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(clips.len(), 1);
            assert_eq!(
                clips[0].1,
                [theme.radius.extra_large, 0.0, 0.0, theme.radius.extra_large]
            );
            for point in [
                detail.origin,
                Point::new(detail.origin.x, detail.origin.y + detail.size.height - 0.5),
            ] {
                let backdrop = list.commands()[..clips[0].0]
                    .iter()
                    .rev()
                    .find_map(|command| match command {
                        DrawCommand::FillRect { rect, color } if rect.contains(point) => {
                            Some(*color)
                        }
                        _ => None,
                    });
                assert_eq!(backdrop, Some(theme.colors.surface_subtle));
            }
        }
    }

    #[test]
    fn virtualized_rows_share_the_theme_row_height_in_measurement_and_painting() {
        let view = fixture();
        let mut theme = Theme::LIGHT;
        theme.layout.settings_row_height = 64.0;
        let bounds = rect(0.0, 0.0, 300.0, 200.0);
        let family_list = FamilyList {
            core: view.core.clone(),
            viewport: bounds,
        };
        let mut text = TextMeasurer::new();
        let count = family_list.entries().len();
        let size = family_list.measure(
            Constraints::loose(Size::new(300.0, f32::INFINITY)),
            &mut MeasureContext {
                theme: &theme,
                typography: &theme.typography,
                text_measurer: &mut text,
            },
        );
        assert_eq!(
            size.height,
            count.max(1) as f32 * theme.layout.settings_row_height
        );
        let mut list = DisplayList::new();
        let mut nodes = Vec::new();
        family_list.paint(
            rect(0.0, 0.0, 300.0, size.height),
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                .with_accessibility_nodes(&mut nodes),
        );
        let rows: Vec<_> = nodes
            .iter()
            .filter(|n| n.role == AccessibilityRole::ListItem)
            .collect();
        assert!(!rows.is_empty());
        assert!(
            rows.len() <= 4,
            "offscreen font rows must remain virtualized"
        );
        assert!(rows.iter().all(|n| n.bounds.size.height
            == theme.layout.settings_row_height - theme.spacing.extra_small * 0.5));
        for pair in rows.windows(2) {
            assert_eq!(
                pair[1].bounds.origin.y - pair[0].bounds.origin.y,
                theme.layout.settings_row_height
            );
        }
    }
    #[test]
    fn font_family_subtitles_fit_material_rows_and_keep_the_same_hit_geometry() {
        use appcore::viewkit::platform::PointerButton;
        for appearance in [Theme::MATERIAL_LIGHT, Theme::MATERIAL_DARK] {
            for scale in [1.0, 24.0 / 13.0] {
                let mut theme = appearance;
                theme.typography.label.size *= scale;
                theme.typography.label.line_height *= scale;
                theme.typography.caption.size *= scale;
                theme.typography.caption.line_height *= scale;
                let view = fixture();
                let viewport = rect(0.0, 0.0, 250.0, 180.0);
                let family_list = FamilyList { core: view.core.clone(), viewport };
                let mut text = TextMeasurer::new();
                let mut nodes = Vec::new();
                let mut list = DisplayList::new();
                family_list.paint(
                    viewport,
                    &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                        .with_accessibility_nodes(&mut nodes),
                );
                let row = nodes.iter().find(|node| node.role == AccessibilityRole::ListItem)
                    .expect("the first visible family");
                let subtitle = list.commands().iter().find_map(|cmd| match cmd {
                    DrawCommand::DrawText { command } if command.text == "1 style"
                        || command.text.ends_with(" styles") => Some(command),
                    _ => None,
                }).expect("the first family's style count");
                let row_bottom = row.bounds.origin.y + row.bounds.size.height;
                assert!(subtitle.bounds.origin.y + subtitle.line_height <= row_bottom + 0.01);
                let position = Point::new(row.bounds.origin.x + 10.0, row_bottom - 1.0);
                let mut events = EventContext::new(&theme, &theme.typography, &mut text);
                for event in [
                    ViewEvent::PointerPressed { position, button: PointerButton::Primary },
                    ViewEvent::PointerReleased { position, button: PointerButton::Primary },
                ] {
                    family_list.handle_event(viewport, &event, &mut events);
                }
                let action = view.core.pending.take();
                assert_eq!(action, Some(Action::Family(row.label.clone().unwrap())));
            }
        }
    }

    #[test]
    fn virtualized_family_selection_survives_window_activation_changes() {
        let view = fixture();
        let mut theme = Theme::LIGHT;
        theme.motion = theme.motion.reduced();
        let selected = view.core.model.borrow().selected.clone().unwrap();
        let face = view.core.model.borrow().face.clone();
        let bounds = rect(0.0, 0.0, 1000.0, 680.0);
        let mut text = TextMeasurer::new();
        for active in [true, false, true] {
            let mut list = DisplayList::new();
            view.paint(
                bounds,
                &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                    .with_window_active(active),
            );
            let color = list
                .commands()
                .iter()
                .find_map(|command| match command {
                    DrawCommand::DrawText { command }
                        if command.text == selected && command.bounds.origin.x < 260.0 =>
                    {
                        Some(command.color)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                color,
                if active {
                    theme.list.selected_foreground
                } else {
                    theme.list.inactive_selected_foreground
                }
            );
            assert_eq!(view.core.model.borrow().selected, Some(selected.clone()));
            assert_eq!(view.core.model.borrow().face, face);
        }
    }
    #[test]
    fn search_and_specimen_fields_share_control_height_and_centered_labels() {
        let view = fixture();
        view.core.specimen.clear();
        let theme = Theme::LIGHT;
        let bounds = rect(0.0, 0.0, 1000.0, 680.0);
        let mut list = DisplayList::new();
        let mut text = TextMeasurer::new();
        view.paint(
            bounds,
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text),
        );
        let search =
            SidebarFrames::new(Frames::new(bounds, false, &theme).sidebar.unwrap(), &theme).search;
        assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::DrawSvg { command } if search.contains(Point::new(command.bounds.origin.x, command.bounds.origin.y)))));
        for placeholder in ["Search fonts", "Type your preview text"] {
            let command = list
                .commands()
                .iter()
                .find_map(|command| match command {
                    DrawCommand::DrawText { command } if command.text == placeholder => {
                        Some(command)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(list.commands().iter().any(|item| matches!(item,
                DrawCommand::FillRoundedRect { rect, color, .. } if *color == theme.text_field.background
                    && rect.size.height == theme.controls.height
                    && rect.contains(command.bounds.origin)
                    && (command.bounds.origin.y + command.line_height * 0.5 - (rect.origin.y + rect.size.height * 0.5 + theme.text_field.text_offset_y)).abs() < 0.01
            )));
        }
    }
}
