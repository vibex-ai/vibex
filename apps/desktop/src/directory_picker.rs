//! In-app directory picker dialog for opening a project folder.
//!
//! Renders a folder browser entirely with GPUI: quick-location rail, search
//! box that doubles as a path field, breadcrumb navigation, and a keyboard-
//! navigable folder list. Picking a folder hands the resolved path back to
//! the workbench; the caller owns opening the workspace.
//!
//! The same browser serves the preview panel's file picker: in
//! [`PickerSelection::File`] the listing adds files, a row click selects one
//! instead of descending, and the confirmed path is a file.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _, FontWeight,
    Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant},
    h_flex,
    input::{Enter as InputEnter, Escape as InputEscape, Input, InputEvent, InputState},
    scroll::ScrollbarAxis,
    tooltip::Tooltip,
    v_flex,
};
use vibex_backend::BackendFacade;
use vibex_desktop_model::{LocaleMode, PROJECT_DIRECTORY_FAVORITE_LIMIT};

use crate::gpui_ext::{PinnedScrollbar as _, ScrollGutter as _};
use crate::locale::{self, ResolvedLocale};
use crate::spinner::Spinner;

const DIRECTORY_PICKER_RAIL_HOVER_TRACK: &str = "directory-picker-rail-hover";
const DIRECTORY_PICKER_LIST_HOVER_TRACK: &str = "directory-picker-list-hover";

/// One browsable entry of the current directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: PathBuf,
    /// Whether the entry is a directory. A file row only exists in a picker
    /// that was asked for a file.
    pub is_dir: bool,
}

/// What a confirmation returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerSelection {
    /// Folders only; the confirmed path is a directory.
    Directory,
    /// Files, plus the folders that lead to them; the confirmed path is a
    /// file.
    File,
}

/// What the picker shows instead of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BrowsePhase {
    Loading,
    Ready,
    Error(String),
}

/// Quick-location rows of the side rail.
#[derive(Debug, Clone, PartialEq, Eq)]
enum QuickLocation {
    Home,
    Drive(usize),
    /// One browse root of a paired authority.
    Root(usize),
    /// One starred directory, indexed into the picker's favorite list.
    Favorite(usize),
}

/// Where a picker listing comes from.
///
/// A local authority and this machine share one filesystem, so the picker
/// browses it directly. A paired authority does not: its directories are the
/// only ones an Agent can run in, and they are listed over Remote v2 within
/// the browse roots the runtime was configured with.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum DirectoryBrowseTarget {
    Local,
    Authority(BackendFacade),
}

/// One resolved listing, whichever filesystem produced it.
struct DirectoryListing {
    /// The directory that produced `entries`.
    path: PathBuf,
    /// Parent directory, absent when `path` is a browse root.
    parent: Option<PathBuf>,
    entries: Vec<DirectoryEntry>,
    /// Browse roots of a paired authority; empty for a local listing.
    roots: Vec<PathBuf>,
}

impl DirectoryBrowseTarget {
    /// Whether listings come from a paired authority.
    pub(crate) fn is_authority(&self) -> bool {
        matches!(self, Self::Authority(_))
    }

    /// Lists `target`, or the authority's first browse root when it is `None`.
    /// Runs on the tokio runtime; keep it free of GPUI state.
    ///
    /// When `fallback_to_default` is true (used for the picker's initial open,
    /// where the caller may have seeded a path from another machine or a
    /// removed folder), a missing or out-of-root path falls back to the
    /// authority's default browse root instead of stranding the dialog on an
    /// error screen with empty quick locations.
    ///
    /// `include_files` only reaches a local listing: the authority's wire
    /// answer is the directories a paired client may browse, so a file picker
    /// never runs against one.
    async fn list(
        &self,
        target: Option<PathBuf>,
        include_files: bool,
        fallback_to_default: bool,
    ) -> Result<DirectoryListing, String> {
        match self {
            Self::Local => {
                let target = target.unwrap_or_default();
                let entries = list_entries(&target, include_files)?;
                Ok(DirectoryListing {
                    parent: target.parent().map(Path::to_path_buf),
                    path: target,
                    entries,
                    roots: Vec::new(),
                })
            }
            Self::Authority(backend) => {
                let requested = target.map(|path| path.to_string_lossy().into_owned());
                let listing = match backend
                    .workspace()
                    .browse_authority_directories(requested.clone())
                    .await
                {
                    Ok(listing) => listing,
                    Err(error)
                        if fallback_to_default
                            && requested.is_some()
                            && is_authority_browse_path_fallback_error(&error.code) =>
                    {
                        backend
                            .workspace()
                            .browse_authority_directories(None)
                            .await
                            .map_err(|fallback_error| {
                                format!("{}: {}", fallback_error.code, fallback_error.message)
                            })?
                    }
                    Err(error) => return Err(format!("{}: {}", error.code, error.message)),
                };
                Ok(DirectoryListing {
                    path: PathBuf::from(listing.path),
                    parent: listing.parent.map(PathBuf::from),
                    entries: listing
                        .entries
                        .into_iter()
                        .map(|entry| DirectoryEntry {
                            name: entry.name,
                            path: PathBuf::from(entry.path),
                            is_dir: true,
                        })
                        .collect(),
                    roots: listing.roots.into_iter().map(PathBuf::from).collect(),
                })
            }
        }
    }
}

fn is_authority_browse_path_fallback_error(code: &str) -> bool {
    matches!(
        code,
        "remote_directory_unavailable"
            | "remote_directory_not_directory"
            | "remote_directory_outside_roots"
    )
}

/// Resolves a local initial directory suggestion to a concrete existing folder.
///
/// If the suggested path exists as a directory, it is used directly. Otherwise
/// it walks up to the nearest existing non-root ancestor (so a cross-OS path
/// such as `/Users/alice/repo` on Linux does not drop to `/`), falling back to
/// `default_root`.
fn resolve_local_initial_directory(requested: Option<PathBuf>, default_root: PathBuf) -> PathBuf {
    let Some(path) = requested else {
        return default_root;
    };
    if path.is_dir() {
        return path;
    }
    path.ancestors()
        .skip(1)
        .find(|ancestor| ancestor.parent().is_some() && ancestor.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or(default_root)
}

#[derive(Clone, Copy)]
struct PickerText {
    search_placeholder: &'static str,
    go_up: &'static str,
    open_path: &'static str,
    places: &'static str,
    starred: &'static str,
    star_folder: &'static str,
    unstar_folder: &'static str,
    home: &'static str,
    choose_here: &'static str,
    choose_file: &'static str,
    cancel: &'static str,
    retry: &'static str,
    loading: &'static str,
    empty: &'static str,
    no_matches: &'static str,
}

fn text(locale: ResolvedLocale, selection: PickerSelection) -> PickerText {
    let files = selection == PickerSelection::File;
    match locale {
        ResolvedLocale::En => PickerText {
            search_placeholder: if files {
                "Filter files, or type a path and press Enter"
            } else {
                "Filter folders, or type a path and press Enter"
            },
            go_up: "Up",
            open_path: "Open this path",
            places: "Places",
            starred: "Starred",
            star_folder: "Star this folder",
            unstar_folder: "Remove from starred",
            home: "Home",
            choose_here: "Open",
            choose_file: "Choose a file",
            cancel: "Cancel",
            retry: "Retry",
            loading: "Loading…",
            empty: if files {
                "No files here"
            } else {
                "No folders here"
            },
            no_matches: if files {
                "No files match"
            } else {
                "No folders match"
            },
        },
        ResolvedLocale::Ja => PickerText {
            search_placeholder: if files {
                "ファイルをフィルタリングするか、パスを入力して Enter キーを押します"
            } else {
                "フォルダーをフィルターするか、パスを入力して Enter キーを押します"
            },
            go_up: "上",
            open_path: "このパスを開く",
            places: "場所",
            starred: "スター付き",
            star_folder: "このフォルダにスターを付けます",
            unstar_folder: "スター付きから削除",
            home: "家",
            choose_here: "開く",
            choose_file: "ファイルを選択してください",
            cancel: "キャンセル",
            retry: "再試行",
            loading: "読み込み中…",
            empty: if files {
                "ここにはファイルがありません"
            } else {
                "ここにはフォルダーがありません"
            },
            no_matches: if files {
                "一致するファイルはありません"
            } else {
                "一致するフォルダーはありません"
            },
        },
        ResolvedLocale::Ko => PickerText {
            search_placeholder: if files {
                "파일을 필터링하거나 경로를 입력하고 Enter를 누르세요."
            } else {
                "폴더를 필터링하거나 경로를 입력하고 Enter를 누르세요."
            },
            go_up: "위로",
            open_path: "이 길을 열어주세요",
            places: "장소",
            starred: "별표 표시됨",
            star_folder: "이 폴더에 별표 표시",
            unstar_folder: "별표표시에서 삭제",
            home: "집",
            choose_here: "열기",
            choose_file: "파일을 선택하세요",
            cancel: "취소",
            retry: "재시도",
            loading: "로드 중…",
            empty: if files {
                "여기에는 파일이 없습니다"
            } else {
                "여기에는 폴더가 없습니다."
            },
            no_matches: if files {
                "일치하는 파일이 없습니다."
            } else {
                "일치하는 폴더가 없습니다."
            },
        },
        ResolvedLocale::De => PickerText {
            search_placeholder: if files {
                "Filtern Sie Dateien oder geben Sie einen Pfad ein und drücken Sie die Eingabetaste"
            } else {
                "Filtern Sie Ordner oder geben Sie einen Pfad ein und drücken Sie die Eingabetaste"
            },
            go_up: "Hoch",
            open_path: "Öffnen Sie diesen Pfad",
            places: "Orte",
            starred: "Mit einem Stern versehen",
            star_folder: "Markieren Sie diesen Ordner",
            unstar_folder: "Aus der Markierung entfernen",
            home: "Heim",
            choose_here: "Offen",
            choose_file: "Wählen Sie eine Datei",
            cancel: "Abbrechen",
            retry: "Versuchen Sie es noch einmal",
            loading: "Laden…",
            empty: if files {
                "Keine Dateien hier"
            } else {
                "Keine Ordner hier"
            },
            no_matches: if files {
                "Es stimmen keine Dateien überein"
            } else {
                "Es stimmen keine Ordner überein"
            },
        },
        ResolvedLocale::Fr => PickerText {
            search_placeholder: if files {
                "Filtrez les fichiers ou saisissez un chemin et appuyez sur Entrée"
            } else {
                "Filtrez les dossiers ou saisissez un chemin et appuyez sur Entrée"
            },
            go_up: "En haut",
            open_path: "Ouvrir ce chemin",
            places: "Lieux",
            starred: "Favoris",
            star_folder: "Star ce dossier",
            unstar_folder: "Supprimer des favoris",
            home: "Maison",
            choose_here: "Ouvert",
            choose_file: "Choisissez un fichier",
            cancel: "Annuler",
            retry: "Réessayer",
            loading: "Chargement…",
            empty: if files {
                "Aucun fichier ici"
            } else {
                "Aucun dossier ici"
            },
            no_matches: if files {
                "Aucun fichier ne correspond"
            } else {
                "Aucun dossier ne correspond"
            },
        },
        ResolvedLocale::Es => PickerText {
            search_placeholder: if files {
                "Filtrar archivos o escribir una ruta y presionar Enter"
            } else {
                "Filtrar carpetas o escribir una ruta y presionar Enter"
            },
            go_up: "Arriba",
            open_path: "Abre este camino",
            places: "Lugares",
            starred: "Destacado",
            star_folder: "Destacar esta carpeta",
            unstar_folder: "Quitar de destacados",
            home: "Hogar",
            choose_here: "Abierto",
            choose_file: "Elige un archivo",
            cancel: "Cancelar",
            retry: "Reintentar",
            loading: "Cargando…",
            empty: if files {
                "No hay archivos aquí"
            } else {
                "No hay carpetas aquí"
            },
            no_matches: if files {
                "Ningún archivo coincide"
            } else {
                "Ninguna carpeta coincide"
            },
        },
        ResolvedLocale::PtBr => PickerText {
            search_placeholder: if files {
                "Filtre os arquivos ou digite um caminho e pressione Enter"
            } else {
                "Filtre as pastas ou digite um caminho e pressione Enter"
            },
            go_up: "Acima",
            open_path: "Abra este caminho",
            places: "Lugares",
            starred: "Com estrela",
            star_folder: "Marque esta pasta com estrela",
            unstar_folder: "Remover da estrela",
            home: "Lar",
            choose_here: "Abrir",
            choose_file: "Escolha um arquivo",
            cancel: "Cancelar",
            retry: "Tentar novamente",
            loading: "Carregando…",
            empty: if files {
                "Nenhum arquivo aqui"
            } else {
                "Não há pastas aqui"
            },
            no_matches: if files {
                "Nenhum arquivo corresponde"
            } else {
                "Nenhuma pasta corresponde"
            },
        },
        ResolvedLocale::Ru => PickerText {
            search_placeholder: if files {
                "Отфильтруйте файлы или введите путь и нажмите Enter."
            } else {
                "Отфильтруйте папки или введите путь и нажмите Enter."
            },
            go_up: "Вверх",
            open_path: "Открыть этот путь",
            places: "Места",
            starred: "Помечено",
            star_folder: "Пометить эту папку",
            unstar_folder: "Удалить из избранного",
            home: "Дом",
            choose_here: "Открыть",
            choose_file: "Выберите файл",
            cancel: "Отмена",
            retry: "Повторить попытку",
            loading: "Загрузка…",
            empty: if files {
                "Здесь нет файлов"
            } else {
                "Здесь нет папок"
            },
            no_matches: if files {
                "Ни один файл не соответствует"
            } else {
                "Ни одна папка не соответствует"
            },
        },
        ResolvedLocale::ZhCn => PickerText {
            search_placeholder: if files {
                "筛选文件，或输入路径后按 Enter"
            } else {
                "筛选文件夹，或输入路径后按 Enter"
            },
            go_up: "上一级",
            open_path: "打开该路径",
            places: "位置",
            starred: "收藏",
            star_folder: "收藏此文件夹",
            unstar_folder: "取消收藏",
            home: "主目录",
            choose_here: "打开",
            choose_file: "请选择文件",
            cancel: "取消",
            retry: "重试",
            loading: "正在加载…",
            empty: if files {
                "这里没有文件"
            } else {
                "这里没有文件夹"
            },
            no_matches: if files {
                "没有匹配的文件"
            } else {
                "没有匹配的文件夹"
            },
        },
        ResolvedLocale::ZhTw => PickerText {
            search_placeholder: if files {
                "篩選檔案，或輸入路徑後按 Enter"
            } else {
                "篩選資料夾，或輸入路徑後按 Enter"
            },
            go_up: "上一層",
            open_path: "開啟該路徑",
            places: "位置",
            starred: "收藏",
            star_folder: "收藏此資料夾",
            unstar_folder: "取消收藏",
            home: "主資料夾",
            choose_here: "開啟",
            choose_file: "請選擇檔案",
            cancel: "取消",
            retry: "重試",
            loading: "載入中…",
            empty: if files {
                "這裡沒有檔案"
            } else {
                "這裡沒有資料夾"
            },
            no_matches: if files {
                "沒有符合的檔案"
            } else {
                "沒有符合的資料夾"
            },
        },
    }
}

/// Callback invoked with the confirmed directory path. Returning `true` asks
/// the host to close the dialog (path accepted); `false` keeps it open.
pub type DirectoryPickHandler = Arc<dyn Fn(String, &mut Window, &mut App) -> bool + 'static>;

/// Callback invoked with the picker's full favorite list after every star
/// toggle, most recently starred first. The host owns persistence; the picker
/// keeps its own copy so the rail and the row stars repaint immediately.
pub type DirectoryFavoritesHandler = Arc<dyn Fn(Vec<String>, &mut App) + 'static>;

/// Row-id offset that keeps authority browse roots apart from local volumes in
/// the quick-location rail.
const ROOT_QUICK_LOCATION_ROW_OFFSET: usize = 1024;
/// Row-id offset that keeps starred directories apart from both of the above.
const FAVORITE_QUICK_LOCATION_ROW_OFFSET: usize = 2048;

pub struct DirectoryPickerDialog {
    locale_mode: LocaleMode,
    /// Whether the dialog returns a folder or a file.
    selection: PickerSelection,
    /// Filesystem the listings come from.
    source: DirectoryBrowseTarget,
    /// Confirm-with-the-primary-action candidate; tracks the browse root.
    selected: Option<PathBuf>,
    /// The current browse root; `None` until the first listing resolves.
    browse_root: Option<PathBuf>,
    /// Parent of the current browse root as reported by the source. `None`
    /// means the root is the top of what may be browsed, so "Up" is disabled
    /// instead of climbing out of the authority's browse roots.
    parent: Option<PathBuf>,
    /// The directory the pending (or failed) browse targeted, for retry.
    retry_target: Option<PathBuf>,
    home: Option<PathBuf>,
    /// This machine's mounted volumes (best-effort; failures just hide rows).
    drives: Vec<PathBuf>,
    /// Browse roots of a paired authority, offered as quick locations.
    roots: Vec<PathBuf>,
    /// Starred directories, most recently starred first. Mirrored to the host
    /// through `on_favorites_change` after every toggle.
    favorites: Vec<PathBuf>,
    entries: Vec<DirectoryEntry>,
    phase: BrowsePhase,
    search_input: Entity<InputState>,
    /// Keyboard highlight within the filtered rows.
    active: usize,
    browse_task: Option<Task<()>>,
    drives_task: Option<Task<()>>,
    focus_pending: bool,
    list_scroll: ScrollHandle,
    rail_scroll: ScrollHandle,
    on_pick: DirectoryPickHandler,
    /// Absent when the host owns no favorites store, which is the case for the
    /// preview panel's file picker: the star affordances are then left out
    /// instead of shown and silently forgotten.
    on_favorites_change: Option<DirectoryFavoritesHandler>,
    _search_events: gpui::Subscription,
}

impl DirectoryPickerDialog {
    // The seed data, the two host callbacks, and GPUI's own `window`/`cx`
    // pair add up past clippy's threshold; bundling them would only move the
    // same eight values into a struct at the single call site.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        locale_mode: LocaleMode,
        initial_dir: Option<PathBuf>,
        favorites: Vec<String>,
        source: DirectoryBrowseTarget,
        on_pick: DirectoryPickHandler,
        on_favorites_change: DirectoryFavoritesHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(
            PickerSelection::Directory,
            locale_mode,
            initial_dir,
            favorites,
            source,
            on_pick,
            Some(on_favorites_change),
            window,
            cx,
        )
    }

    /// The same browser, opened to choose a file.
    ///
    /// It browses this machine: the runtime lists files for a local workspace
    /// only, and the host that opened a workspace picker owns the favorites
    /// store, so this entry point shows no stars.
    pub fn new_file_picker(
        locale_mode: LocaleMode,
        initial_dir: Option<PathBuf>,
        on_pick: DirectoryPickHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(
            PickerSelection::File,
            locale_mode,
            initial_dir,
            Vec::new(),
            DirectoryBrowseTarget::Local,
            on_pick,
            None,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        selection: PickerSelection,
        locale_mode: LocaleMode,
        initial_dir: Option<PathBuf>,
        favorites: Vec<String>,
        source: DirectoryBrowseTarget,
        on_pick: DirectoryPickHandler,
        on_favorites_change: Option<DirectoryFavoritesHandler>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = locale::resolve_locale(locale_mode, locale::system_locale());
        let placeholder = text(locale, selection).search_placeholder;
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let search_events = cx.subscribe(&search_input, |this, _, event: &InputEvent, cx| {
            // Reset the highlight when the filter text changes. Enter and
            // Escape are handled by the picker card's action/key handlers
            // before Dialog's surface can turn propagated input::Enter into a
            // bare Confirm.
            if matches!(event, InputEvent::Change) {
                this.active = 0;
                cx.notify();
            }
        });
        let local = !source.is_authority();
        let mut dialog = Self {
            locale_mode,
            selection,
            source,
            selected: None,
            browse_root: None,
            parent: None,
            retry_target: None,
            home: local.then(user_home_directory).flatten(),
            drives: Vec::new(),
            roots: Vec::new(),
            favorites: favorites.into_iter().map(PathBuf::from).collect(),
            entries: Vec::new(),
            phase: BrowsePhase::Loading,
            search_input,
            active: 0,
            browse_task: None,
            drives_task: None,
            focus_pending: true,
            list_scroll: ScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            on_pick,
            on_favorites_change,
            _search_events: search_events,
        };
        dialog.browse_with_fallback(initial_dir, true, cx);
        if local {
            dialog.load_drives(cx);
        }
        dialog
    }

    /// Whether this host can persist stars at all.
    fn starring(&self) -> bool {
        self.on_favorites_change.is_some()
    }

    /// Whether the picker is choosing files.
    fn picking_files(&self) -> bool {
        self.selection == PickerSelection::File
    }

    fn locale(&self) -> ResolvedLocale {
        locale::resolve_locale(self.locale_mode, locale::system_locale())
    }

    /// Preferred starting root: the requested directory, else the user home,
    /// else the filesystem root.
    fn default_root(&self) -> PathBuf {
        self.home
            .clone()
            .or_else(|| Some(PathBuf::from("/")))
            .unwrap_or_default()
    }

    fn load_drives(&mut self, cx: &mut Context<Self>) {
        let runner = gpui_tokio::Tokio::spawn(cx, async move { detect_drives() });
        self.drives_task = Some(cx.spawn(async move |this, cx| {
            let drives = runner.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.drives = drives;
                cx.notify();
            });
        }));
    }

    /// Browses `target`. A local browse always resolves to a concrete
    /// directory; an authority browse lets the runtime answer with its first
    /// browse root when the caller has none to suggest.
    fn browse(&mut self, target: Option<PathBuf>, cx: &mut Context<Self>) {
        self.browse_with_fallback(target, false, cx);
    }

    fn browse_with_fallback(
        &mut self,
        target: Option<PathBuf>,
        fallback_to_default: bool,
        cx: &mut Context<Self>,
    ) {
        let target = match &self.source {
            DirectoryBrowseTarget::Local if fallback_to_default => {
                Some(resolve_local_initial_directory(target, self.default_root()))
            }
            DirectoryBrowseTarget::Local => Some(target.unwrap_or_else(|| self.default_root())),
            DirectoryBrowseTarget::Authority(_) => target,
        };
        self.retry_target = target.clone();
        self.phase = BrowsePhase::Loading;
        self.entries.clear();
        self.active = 0;
        self.browse_task = Some({
            let source = self.source.clone();
            let include_files = self.picking_files();
            let browse_target = target;
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                source
                    .list(browse_target, include_files, fallback_to_default)
                    .await
            });
            cx.spawn(async move |this, cx| {
                let listing = runner.await.unwrap_or_else(|error| Err(error.to_string()));
                let _ = this.update(cx, |this, cx| {
                    match listing {
                        Ok(listing) => {
                            this.browse_root = Some(listing.path.clone());
                            // A folder picker confirms the directory it is
                            // showing; a file picker confirms a file, and the
                            // reader has not pointed at one yet.
                            this.selected = match this.selection {
                                PickerSelection::Directory => Some(listing.path),
                                PickerSelection::File => None,
                            };
                            this.parent = listing.parent;
                            if !listing.roots.is_empty() {
                                this.roots = listing.roots;
                            }
                            this.entries = listing.entries;
                            this.phase = BrowsePhase::Ready;
                        }
                        Err(error) => {
                            // An authority that never answered has no roots to
                            // offer yet, so Retry falls back to its first root
                            // instead of repeating the path that just failed.
                            if this.source.is_authority() && this.roots.is_empty() {
                                this.retry_target = None;
                            }
                            this.phase = BrowsePhase::Error(error);
                        }
                    }
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    /// Rows visible under the current query. A query that reads as a path
    /// filters nothing; it is a navigation request the Enter handler resolves
    /// instead.
    fn filtered_entries(&self, cx: &App) -> Vec<DirectoryEntry> {
        let query = self.search_input.read(cx).value().trim().to_string();
        if query_reads_as_path(&query, self.source.is_authority()) {
            return Vec::new();
        }
        if query.is_empty() {
            return self.entries.clone();
        }
        let query = query.to_lowercase();
        self.entries
            .iter()
            .filter(|entry| entry.name.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    fn clear_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
    }

    /// Follows the search query as a path.
    ///
    /// A local browse can check the filesystem before asking for a listing; an
    /// authority browse cannot, so the query goes to the runtime, which either
    /// resolves it or explains why it will not. Returns `true` when the query
    /// named a file and the dialog should close.
    fn open_query_path(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let query = self.search_input.read(cx).value().trim().to_string();
        let query = if self.source.is_authority() {
            query
        } else {
            expand_query(&query, self.home.as_deref())
        };
        if query.is_empty() {
            return false;
        }
        if self.source.is_authority() {
            self.clear_query(window, cx);
            self.browse(Some(PathBuf::from(query)), cx);
            return false;
        }
        let path = PathBuf::from(&query);
        if path.is_dir() {
            let path = path
                .canonicalize()
                .map(vibex_core::workspace::simplify_windows_verbatim_path)
                .unwrap_or(path);
            self.clear_query(window, cx);
            self.browse(Some(path), cx);
            return false;
        }
        if self.picking_files() && path.is_file() {
            self.selected = Some(
                path.canonicalize()
                    .map(vibex_core::workspace::simplify_windows_verbatim_path)
                    .unwrap_or(path),
            );
            self.clear_query(window, cx);
            return self.confirm(window, cx);
        }
        false
    }

    /// Enter in the search field: follow the highlighted row, else the query
    /// as a path. Returns `true` when the dialog should close.
    fn activate_focused_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let rows = self.filtered_entries(cx);
        if let Some(entry) = rows.get(self.active).cloned() {
            self.clear_query(window, cx);
            if entry.is_dir {
                self.browse(Some(entry.path), cx);
                return false;
            }
            self.selected = Some(entry.path);
            return self.confirm(window, cx);
        }
        self.open_query_path(window, cx)
    }

    fn handle_enter(
        &mut self,
        secondary: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if secondary {
            if self.confirm(window, cx) {
                window.close_dialog(cx);
            }
        } else if !shift && self.activate_focused_row(window, cx) {
            window.close_dialog(cx);
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.parent.clone() {
            self.browse(Some(parent), cx);
        }
    }

    fn goto_quick_location(&mut self, location: QuickLocation, cx: &mut Context<Self>) {
        let target = match &location {
            QuickLocation::Home => self.home.clone(),
            QuickLocation::Drive(ix) => self.drives.get(*ix).cloned(),
            QuickLocation::Root(ix) => self.roots.get(*ix).cloned(),
            QuickLocation::Favorite(ix) => self.favorites.get(*ix).cloned(),
        };
        if let Some(target) = target {
            self.browse(Some(target), cx);
        }
    }

    fn is_favorite(&self, path: &Path) -> bool {
        self.favorites.iter().any(|favorite| favorite == path)
    }

    /// Stars/unstars `path`, then hands the whole list to the host, which owns
    /// persistence. The newest star leads so the rail shows it at once.
    fn toggle_favorite(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(on_favorites_change) = self.on_favorites_change.clone() else {
            return;
        };
        toggle_favorite_path(&mut self.favorites, path);
        let favorites = self
            .favorites
            .iter()
            .map(|favorite| favorite.to_string_lossy().into_owned())
            .collect();
        on_favorites_change(favorites, cx);
        cx.notify();
    }

    /// ⌘D on the highlighted row: the keyboard path to that row's star.
    fn toggle_active_favorite(&mut self, cx: &mut Context<Self>) {
        if !self.starring() {
            return;
        }
        let Some(entry) = self.filtered_entries(cx).get(self.active).cloned() else {
            return;
        };
        self.toggle_favorite(entry.path, cx);
    }

    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.filtered_entries(cx).len();
        if count == 0 {
            return;
        }
        let next = (self.active as isize + delta).clamp(0, count as isize - 1) as usize;
        if next != self.active {
            self.active = next;
            self.list_scroll.scroll_to_item(next);
            cx.notify();
        }
    }

    /// Primary action: confirm the directory currently browsed (the path the
    /// footer displays), or the file the reader picked. Highlighted rows are
    /// only a navigation target — Enter descends into them, or confirms the
    /// file it points at. Returns `true` when the dialog should close.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.phase != BrowsePhase::Ready {
            return false;
        }
        let Some(target) = self.selected.clone() else {
            return false;
        };
        if self.picking_files() && !target.is_file() {
            return false;
        }
        self.clear_query(window, cx);
        self.submit(target, window, cx)
    }

    fn submit(&mut self, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let handler = self.on_pick.clone();
        let path = target.to_string_lossy().into_owned();
        handler(path, window, cx)
    }

    pub fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let strings = text(self.locale(), self.selection);
        let is_dark = cx.theme().is_dark();
        let foreground = crate::theme::semantic_color("popover-foreground", is_dark);
        let primary = cx.theme().primary;
        // A file picker has nothing to confirm until a file row is chosen, so
        // the footer asks for one instead of showing the browsed directory.
        let selected_label = match self.selected.as_ref() {
            Some(path) => path.to_string_lossy().into_owned(),
            None if self.phase == BrowsePhase::Ready && self.picking_files() => {
                strings.choose_file.to_string()
            }
            None if matches!(self.phase, BrowsePhase::Error(_)) => String::new(),
            None => strings.loading.to_string(),
        };
        let footer_icon = if self.picking_files() && self.selected.is_some() {
            IconName::File
        } else {
            IconName::FolderOpen
        };
        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(footer_icon)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(primary),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .text_color(foreground.opacity(0.75))
                            .child(selected_label),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        Button::new("directory-picker-cancel")
                            .small()
                            .secondary()
                            .label(strings.cancel)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("directory-picker-choose")
                            .small()
                            .primary()
                            .label(strings.choose_here)
                            .disabled(self.phase != BrowsePhase::Ready || self.selected.is_none())
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                if this.confirm(window, cx) {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            )
    }

    /// One row of the rail's quick-location column. A starred directory keeps a
    /// filled star that removes it again; every row navigates on click.
    fn render_rail_row(
        &self,
        location: QuickLocation,
        label: SharedString,
        path_tooltip: Option<SharedString>,
        is_active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let foreground = crate::theme::semantic_color("popover-foreground", is_dark);
        let muted = crate::theme::semantic_color("muted-foreground", is_dark);
        let primary = cx.theme().primary;
        let icon = match location {
            QuickLocation::Home => IconName::CircleUser,
            QuickLocation::Drive(_) => IconName::HardDrive,
            QuickLocation::Root(_) => IconName::Globe,
            // A starred row reads as the folder it is; the trailing star is
            // the control that removes it again.
            QuickLocation::Favorite(_) => IconName::Folder,
        };
        let row_key = match location {
            QuickLocation::Home => 0usize,
            QuickLocation::Drive(ix) => ix + 1,
            // Local volumes and authority roots never share a rail; the
            // offsets keep their row ids distinct anyway.
            QuickLocation::Root(ix) => ix + ROOT_QUICK_LOCATION_ROW_OFFSET,
            QuickLocation::Favorite(ix) => ix + FAVORITE_QUICK_LOCATION_ROW_OFFSET,
        };
        let favorite_index = match location {
            QuickLocation::Favorite(ix) => Some(ix),
            _ => None,
        };
        let target = location;
        let owner = cx.entity_id();
        let glide_key = SharedString::from(format!("rail-row-{row_key}"));
        let mut row = h_flex()
            .id(("directory-picker-location", row_key))
            .min_h(px(30.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .gap_2()
            .text_xs()
            .cursor_pointer()
            .on_hover(crate::glide_fill::glide_row_listener(
                owner,
                DIRECTORY_PICKER_RAIL_HOVER_TRACK,
                glide_key.clone(),
                is_active,
            ))
            .on_prepaint(crate::glide_fill::glide_row_prepaint(
                DIRECTORY_PICKER_RAIL_HOVER_TRACK,
                glide_key,
                crate::glide_fill::GLIDE_ROW_RADIUS_SM,
                is_active,
            ))
            .when(is_active, |row| {
                row.bg(primary.opacity(0.14)).text_color(foreground)
            })
            .when(!is_active, |row| row.text_color(muted))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.goto_quick_location(target.clone(), cx);
            }))
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(if is_active { primary } else { muted }),
            )
            .child(div().min_w_0().flex_1().truncate().child(label));
        if let Some(path) = path_tooltip {
            row = row.tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx));
        }
        if let Some(index) = favorite_index {
            row = row.child(favorite_star(
                ("directory-picker-location-star", row_key),
                true,
                SharedString::from(text(self.locale(), self.selection).unstar_folder),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(path) = this.favorites.get(index).cloned() {
                        this.toggle_favorite(path, cx);
                    }
                }),
                cx,
            ));
        }
        row.into_any_element()
    }
}

/// Stars/unstars `path` in `favorites`, newest first. The list is bounded to
/// [`PROJECT_DIRECTORY_FAVORITE_LIMIT`], so the oldest star falls off the end.
fn toggle_favorite_path(favorites: &mut Vec<PathBuf>, path: PathBuf) {
    match favorites.iter().position(|favorite| favorite == &path) {
        Some(index) => {
            favorites.remove(index);
        }
        None => {
            favorites.retain(|favorite| favorite != &path);
            favorites.insert(0, path);
            favorites.truncate(PROJECT_DIRECTORY_FAVORITE_LIMIT);
        }
    }
}

/// The star toggle trailing a folder row or a starred rail row. It stays
/// visible at rest — a star is state, not a hover reward — and stops the click
/// so the row underneath is not activated too.
fn favorite_star(
    id: (&'static str, usize),
    starred: bool,
    tooltip: SharedString,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let muted_bg = crate::theme::semantic_color("muted", is_dark);
    div()
        .id(id)
        .flex_none()
        .size(px(22.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(muted_bg.opacity(0.6)))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(
            Icon::new(if starred {
                IconName::StarFill
            } else {
                IconName::Star
            })
            .size(px(13.0))
            .text_color(if starred {
                cx.theme().warning
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            }),
        )
        .into_any_element()
}

/// A muted group label above a run of rail rows.
fn rail_section_label(label: &'static str, top_padding: f32, muted: Hsla) -> AnyElement {
    div()
        .px(px(8.0))
        .pt(px(top_padding))
        .pb(px(6.0))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted.opacity(0.7))
        .child(label)
        .into_any_element()
}

impl gpui::Render for DirectoryPickerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_pending {
            self.focus_pending = false;
            let handle = self.search_input.focus_handle(cx);
            window.focus(&handle, cx);
        }
        let strings = text(self.locale(), self.selection);
        let is_dark = cx.theme().is_dark();
        let foreground = crate::theme::semantic_color("popover-foreground", is_dark);
        let muted = crate::theme::semantic_color("muted-foreground", is_dark);
        let border = crate::theme::semantic_color("border", is_dark);
        let muted_bg = crate::theme::semantic_color("muted", is_dark);
        let danger = cx.theme().danger;
        let primary = cx.theme().primary;

        let rows = self.filtered_entries(cx);
        let loading = self.phase == BrowsePhase::Loading;
        let load_error = match &self.phase {
            BrowsePhase::Error(error) => Some(error.clone()),
            _ => None,
        };
        let query = self.search_input.read(cx).value().trim().to_string();
        let query_is_path = query_reads_as_path(&query, self.source.is_authority());

        let browse_root = self.browse_root.clone();
        let can_go_up = self.parent.is_some();

        // Quick-location rail rows: a local browse offers this machine's home
        // and mounted volumes; a paired authority offers the roots it allows
        // browsing, which is the only place its directories can be reached.
        let quick_rows: Vec<(QuickLocation, SharedString)> = if self.source.is_authority() {
            self.roots
                .iter()
                .enumerate()
                .map(|(ix, root)| {
                    (
                        QuickLocation::Root(ix),
                        SharedString::from(root.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        } else {
            let mut rows = vec![(QuickLocation::Home, SharedString::from(strings.home))];
            rows.extend(self.drives.iter().enumerate().map(|(ix, drive)| {
                let label = drive
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned().into())
                    .unwrap_or_else(|| drive.to_string_lossy().into_owned().into());
                (QuickLocation::Drive(ix), label)
            }));
            rows
        };
        // Starred directories are their own rail group, newest first. Each row
        // shows the folder name and keeps the full path in its tooltip, since
        // two starred folders may share a name.
        let favorite_rows: Vec<(QuickLocation, SharedString, SharedString)> = self
            .favorites
            .iter()
            .enumerate()
            .map(|(ix, favorite)| {
                let path = SharedString::from(favorite.to_string_lossy().into_owned());
                let label = favorite
                    .file_name()
                    .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| path.clone());
                (QuickLocation::Favorite(ix), label, path)
            })
            .collect();
        let active_location: Option<QuickLocation> = browse_root.as_ref().and_then(|root| {
            let built_in = if self.source.is_authority() {
                self.roots
                    .iter()
                    .position(|candidate| candidate == root)
                    .map(QuickLocation::Root)
            } else if self.home.as_ref().is_some_and(|home| root == home) {
                Some(QuickLocation::Home)
            } else {
                self.drives
                    .iter()
                    .position(|drive| drive == root)
                    .map(QuickLocation::Drive)
            };
            // A starred copy of a built-in place does not steal its highlight;
            // either row leads to the same directory.
            built_in.or_else(|| {
                self.favorites
                    .iter()
                    .position(|favorite| favorite == root)
                    .map(QuickLocation::Favorite)
            })
        });

        // Breadcrumbs fold the authority's browse root into one crumb, so the
        // trail can never offer a target above the boundary the runtime set.
        let breadcrumbs = browse_root
            .as_ref()
            .map(|root| {
                if self.source.is_authority() {
                    let base = self
                        .roots
                        .iter()
                        .filter(|candidate| root.starts_with(candidate))
                        .max_by_key(|candidate| candidate.components().count());
                    match base {
                        Some(base) => {
                            breadcrumb_segments(root, Some(base), &base.to_string_lossy())
                        }
                        None => breadcrumb_segments(root, None, strings.home),
                    }
                } else {
                    breadcrumb_segments(root, self.home.as_deref(), strings.home)
                }
            })
            .unwrap_or_default();
        let last_crumb = breadcrumbs.len().saturating_sub(1);

        let list: AnyElement = if loading {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .size(px(36.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.0))
                        .bg(muted_bg.opacity(0.4))
                        .child(Spinner::new()),
                )
                .child(div().text_sm().text_color(muted).child(strings.loading))
                .into_any_element()
        } else if let Some(error) = load_error {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(20.0))
                        .text_color(danger),
                )
                .child(
                    div()
                        .max_w(px(380.0))
                        .text_center()
                        .text_xs()
                        .text_color(muted)
                        .child(error),
                )
                .child(
                    Button::new("directory-picker-retry")
                        .small()
                        .secondary()
                        .label(strings.retry)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let target = this.retry_target.clone();
                            this.browse(target, cx);
                        })),
                )
                .into_any_element()
        } else if rows.is_empty() {
            Empty::new()
                .gap_2()
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .mb_0()
                                .size(px(44.0))
                                .rounded(px(12.0))
                                .bg(muted_bg.opacity(0.4))
                                .child(
                                    Icon::new(if self.picking_files() {
                                        IconName::File
                                    } else {
                                        IconName::FolderOpen
                                    })
                                    .size(px(20.0))
                                    .text_color(muted),
                                ),
                        )
                        .description(EmptyDescription::new().text_color(muted).child(
                            if query.is_empty() {
                                strings.empty
                            } else {
                                strings.no_matches
                            },
                        )),
                )
                .content(EmptyContent::new().when(query_is_path, |content| {
                    content.child(
                        Button::new("directory-picker-go-path")
                            .small()
                            .secondary()
                            .label(strings.open_path)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                if this.open_query_path(window, cx) {
                                    window.close_dialog(cx);
                                }
                            })),
                    )
                }))
                .into_any_element()
        } else {
            let entries = rows;
            let list_owner = cx.entity_id();
            let list_glide_color = crate::glide_fill::glide_popover_color(cx);
            v_flex()
                .id("directory-picker-list")
                .relative()
                .flex_1()
                .min_h_0()
                .track_scroll(&self.list_scroll)
                .overflow_y_scroll()
                .pinned_scrollbar(&self.list_scroll, ScrollbarAxis::Vertical)
                // The row's trailing affordance — a star, a size — ends at
                // the region's edge, so the bar's lane is kept clear.
                .scroll_gutter()
                .gap(px(2.0))
                .pt(px(2.0))
                .pb(px(4.0))
                .on_hover(crate::glide_fill::glide_container_listener(
                    list_owner,
                    DIRECTORY_PICKER_LIST_HOVER_TRACK,
                ))
                .child(crate::glide_fill::glide_backdrop(
                    DIRECTORY_PICKER_LIST_HOVER_TRACK,
                    list_glide_color,
                    false,
                ))
                .children(entries.into_iter().enumerate().map(|(ix, entry)| {
                    let is_active = ix == self.active;
                    let is_dir = entry.is_dir;
                    let name: SharedString = entry.name.clone().into();
                    let path = entry.path.clone();
                    let star_path = path.clone();
                    let starred = self.is_favorite(&entry.path);
                    let row_glide_key = SharedString::from(format!("dir-entry-{ix}"));
                    h_flex()
                        .id(("directory-picker-row", ix))
                        .min_h(px(32.0))
                        .px_2()
                        .rounded(px(6.0))
                        .gap_2()
                        .text_sm()
                        .cursor_pointer()
                        .on_hover(crate::glide_fill::glide_row_listener(
                            list_owner,
                            DIRECTORY_PICKER_LIST_HOVER_TRACK,
                            row_glide_key.clone(),
                            is_active,
                        ))
                        .on_prepaint(crate::glide_fill::glide_row_prepaint(
                            DIRECTORY_PICKER_LIST_HOVER_TRACK,
                            row_glide_key,
                            crate::glide_fill::GLIDE_ROW_RADIUS_SM,
                            is_active,
                        ))
                        .when(is_active, |row| {
                            row.bg(primary.opacity(0.14)).text_color(foreground)
                        })
                        .when(!is_active, |row| row.text_color(foreground.opacity(0.9)))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.active = ix;
                            if is_dir {
                                this.clear_query(window, cx);
                                this.browse(Some(path.clone()), cx);
                                return;
                            }
                            // A file row is the answer this dialog is asking
                            // for: the first click names it, a double click
                            // takes it, the same way a native file dialog
                            // behaves.
                            this.selected = Some(path.clone());
                            let double_click = matches!(
                                event,
                                ClickEvent::Mouse(mouse) if mouse.up.click_count > 1
                            );
                            if double_click && this.confirm(window, cx) {
                                window.close_dialog(cx);
                                return;
                            }
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if is_dir {
                                IconName::Folder
                            } else {
                                IconName::File
                            })
                            .size(px(15.0))
                            .flex_none()
                            .text_color(if is_active {
                                primary
                            } else {
                                muted
                            }),
                        )
                        // The name owns the free width so the star stays pinned
                        // to the row's trailing edge however long the name is.
                        .child(div().min_w_0().flex_1().truncate().child(name))
                        // Only a folder can be starred, and only when the host
                        // has somewhere to keep the star.
                        .when(is_dir && self.starring(), |row| {
                            row.child(favorite_star(
                                ("directory-picker-row-star", ix),
                                starred,
                                SharedString::from(if starred {
                                    strings.unstar_folder
                                } else {
                                    strings.star_folder
                                }),
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.toggle_favorite(star_path.clone(), cx);
                                }),
                                cx,
                            ))
                        })
                }))
                .into_any_element()
        };

        // The rail scrolls as one column: the built-in places, then the starred
        // directories the user added. The starred group is omitted entirely
        // while it is empty, so the rail never shows a header without rows.
        let mut rail_rows: Vec<AnyElement> = Vec::new();
        rail_rows.push(rail_section_label(strings.places, 0.0, muted));
        rail_rows.extend(quick_rows.into_iter().map(|(location, label)| {
            let is_active = active_location.as_ref() == Some(&location);
            self.render_rail_row(location, label, None, is_active, cx)
        }));
        if !favorite_rows.is_empty() {
            rail_rows.push(rail_section_label(strings.starred, 10.0, muted));
            rail_rows.extend(favorite_rows.into_iter().map(|(location, label, path)| {
                let is_active = active_location.as_ref() == Some(&location);
                self.render_rail_row(location, label, Some(path), is_active, cx)
            }));
        }

        let rail_owner = cx.entity_id();
        let rail_glide_color = crate::glide_fill::glide_popover_color(cx);
        let rail = v_flex()
            .w(px(172.0))
            .flex_none()
            .border_l_1()
            .border_color(border.opacity(0.6))
            .px(px(8.0))
            .pt(px(10.0))
            .pb(px(8.0))
            .child(
                v_flex()
                    .id("directory-picker-rail")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.0))
                    .track_scroll(&self.rail_scroll)
                    .overflow_y_scroll()
                    .pinned_scrollbar(&self.rail_scroll, ScrollbarAxis::Vertical)
                    // A starred location's unstar control sits at the row's
                    // trailing edge, so the rail keeps the bar's lane clear.
                    .scroll_gutter()
                    .on_hover(crate::glide_fill::glide_container_listener(
                        rail_owner,
                        DIRECTORY_PICKER_RAIL_HOVER_TRACK,
                    ))
                    .child(crate::glide_fill::glide_backdrop(
                        DIRECTORY_PICKER_RAIL_HOVER_TRACK,
                        rail_glide_color,
                        false,
                    ))
                    .children(rail_rows),
            );

        let crumbs = h_flex()
            .flex_wrap()
            .min_w_0()
            .flex_1()
            .items_center()
            .gap(px(2.0))
            .text_xs()
            .children(breadcrumbs.into_iter().enumerate().map(|(ix, crumb)| {
                let is_last = ix == last_crumb;
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_color(muted.opacity(0.6))
                            .child(SharedString::from("/")),
                    )
                    .child(if is_last {
                        div()
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(primary.opacity(0.10))
                            .text_color(foreground)
                            .font_weight(FontWeight::MEDIUM)
                            .child(crumb.label)
                            .into_any_element()
                    } else {
                        let path = crumb.path;
                        div()
                            .id(("directory-picker-crumb", ix))
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .text_color(muted)
                            .hover(|style| style.text_color(foreground).bg(muted_bg.opacity(0.6)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.browse(Some(path.clone()), cx);
                            }))
                            .child(crumb.label)
                            .into_any_element()
                    })
            }));

        v_flex()
            .size_full()
            .min_h_0()
            .id("directory-picker-card")
            // The dialog's own Enter/Escape bindings are disabled, and
            // `gpui-component`'s dialog surface also turns propagated
            // `input::Enter` into `Confirm` unconditionally. Consume both
            // input actions here (plus raw keys when focus is outside the
            // input) so a plain Enter descends instead of confirming.
            .on_action(cx.listener(|this, action: &InputEnter, window, cx| {
                this.handle_enter(action.secondary, action.shift, window, cx);
            }))
            .on_action(cx.listener(|_, _: &InputEscape, window, cx| {
                window.close_dialog(cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "up" if !event.keystroke.modifiers.modified() => {
                        this.move_active(-1, cx);
                        cx.stop_propagation();
                    }
                    "down" if !event.keystroke.modifiers.modified() => {
                        this.move_active(1, cx);
                        cx.stop_propagation();
                    }
                    "d" if event.keystroke.modifiers.secondary(cx) => {
                        this.toggle_active_favorite(cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        this.handle_enter(
                            event.keystroke.modifiers.secondary(cx),
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                    "escape" => {
                        window.close_dialog(cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(
                // Search bar: filter input + up button.
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .pb_2()
                    .child(
                        // `Input` owns its border and focus ring, so the field
                        // only needs the flex slot.
                        Input::new(&self.search_input)
                            .small()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small().text_color(muted)),
                    )
                    .child(
                        Button::new("directory-picker-up")
                            .small()
                            .secondary()
                            .icon(IconName::ArrowUp)
                            .tooltip(SharedString::from(strings.go_up))
                            .disabled(loading || !can_go_up)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.go_up(cx);
                            })),
                    ),
            )
            .child(
                // Folder column (breadcrumbs above the list) beside the
                // full-height places rail.
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .min_h(px(28.0))
                                    .px_1()
                                    .child(crumbs),
                            )
                            .child(list),
                    )
                    .child(rail),
            )
    }
}

struct Crumb {
    label: SharedString,
    path: PathBuf,
}

/// Breadcrumb segments for `path`, folding everything up to `home` into a
/// single translated "Home" crumb when the path sits at or under it.
fn breadcrumb_segments(path: &Path, home: Option<&Path>, home_label: &str) -> Vec<Crumb> {
    let mut segments: Vec<Crumb> = Vec::new();
    let (folded, visible): (Option<PathBuf>, &Path) = match home {
        Some(home) if path.starts_with(home) => (
            Some(home.to_path_buf()),
            path.strip_prefix(home).unwrap_or_else(|_| Path::new("")),
        ),
        _ => (None, path),
    };
    if let Some(ref fold) = folded {
        segments.push(Crumb {
            label: SharedString::from(home_label),
            path: fold.clone(),
        });
    }
    // Accumulate from the folded base (or the path root) so every crumb
    // target stays absolute; segments below the home fold would otherwise
    // browse a relative path and fail to list.
    let mut accumulated = folded.unwrap_or_default();
    let mut components = visible.components().peekable();
    while let Some(component) = components.next() {
        accumulated.push(component.as_os_str());
        // On Windows, `C:\media` yields `Prefix("C:")` followed by `RootDir`.
        // Combine them into one absolute root crumb (`C:\`) instead of
        // emitting a drive-relative `C:` crumb.
        if matches!(component, std::path::Component::Prefix(_))
            && matches!(components.peek(), Some(std::path::Component::RootDir))
        {
            continue;
        }
        let label = accumulated
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| accumulated.to_string_lossy().into_owned());
        segments.push(Crumb {
            label: SharedString::from(label),
            path: accumulated.clone(),
        });
    }
    segments
}

/// Lists `path`, hidden entries excluded, sorted case-insensitively with the
/// folders first. `include_files` adds file rows, which is what a file picker
/// browses; a folder picker only ever shows directories. Runs on the tokio
/// runtime; keep it free of GPUI state.
fn list_entries(path: &Path, include_files: bool) -> Result<Vec<DirectoryEntry>, String> {
    let mut entries = Vec::new();
    let read_dir = std::fs::read_dir(path).map_err(|error| error.to_string())?;
    for entry in read_dir.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // A symlinked directory is browsable; a broken link fails `metadata`
        // and is skipped rather than failing the listing.
        let is_dir = if file_type.is_symlink() {
            entry
                .path()
                .metadata()
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false)
        } else {
            file_type.is_dir()
        };
        if !is_dir && !include_files {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        entries.push(DirectoryEntry {
            name,
            path: entry.path(),
            is_dir,
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

/// Best-effort detection of this machine's mounted volumes. Failures simply
/// leave the rail with the Home row. Runs on the tokio runtime; keep it free
/// of GPUI state.
fn detect_drives() -> Vec<PathBuf> {
    detect_drives_sync()
}

#[cfg(target_os = "linux")]
fn detect_drives_sync() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let Ok(content) = std::fs::read_to_string("/proc/self/mounts") else {
        return roots;
    };
    for line in content.lines() {
        let mut fields = line.split_whitespace();
        let (_device, mount_point, filesystem) = match (fields.next(), fields.next(), fields.next())
        {
            (Some(device), Some(point), Some(fs)) => (device, point, fs),
            _ => continue,
        };
        if !matches!(
            filesystem,
            "ext2"
                | "ext3"
                | "ext4"
                | "xfs"
                | "btrfs"
                | "zfs"
                | "f2fs"
                | "ntfs"
                | "vfat"
                | "exfat"
                | "apfs"
                | "fuseblk"
                | "exfat-fuse"
                | "ntfs-3g"
        ) {
            continue;
        }
        let path = PathBuf::from(decode_mount_path(mount_point));
        // Skip the root filesystem itself (the breadcrumb path and Home
        // already cover it) and anything unreadable.
        if path == Path::new("/") || !path.is_dir() {
            continue;
        }
        // Skip duplicates nested under a volume already listed (e.g. a bind
        // mount inside an external drive).
        if roots
            .iter()
            .any(|existing: &PathBuf| path.starts_with(existing))
        {
            continue;
        }
        roots.push(path);
    }
    roots.sort();
    roots
}

#[cfg(target_os = "macos")]
fn detect_drives_sync() -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;

    let mut roots: Vec<PathBuf> = Vec::new();
    let Ok(read_dir) = std::fs::read_dir("/Volumes") else {
        return roots;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            roots.push(path);
        }
    }
    // The boot volume appears under /Volumes but is the same filesystem as
    // "/", so the breadcrumb path already covers it.
    if let Ok(root_dev) = std::fs::metadata("/").map(|metadata| metadata.dev()) {
        roots.retain(|path| {
            std::fs::metadata(path)
                .map(|metadata| metadata.dev() != root_dev)
                .unwrap_or(false)
        });
    }
    roots.sort();
    roots
}

#[cfg(target_os = "windows")]
fn detect_drives_sync() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", letter as char));
        if root.is_dir() {
            roots.push(root);
        }
    }
    roots
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn detect_drives_sync() -> Vec<PathBuf> {
    Vec::new()
}

/// Decodes `/proc/self/mounts` octal escapes (`\040` space, `\011` tab,
/// `\134` backslash, generic `\nnn`).
#[cfg(target_os = "linux")]
fn decode_mount_path(raw: &str) -> String {
    let mut decoded = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(current) = chars.next() {
        if current != '\\' {
            decoded.push(current);
            continue;
        }
        let digits: Vec<u32> = (0..3)
            .filter_map(|_| chars.next().and_then(|digit| digit.to_digit(8)))
            .collect();
        if digits.len() == 3 {
            let code = digits[0] * 64 + digits[1] * 8 + digits[2];
            decoded.push(char::from_u32(code).unwrap_or('_'));
        } else {
            decoded.push('\\');
        }
    }
    decoded
}

/// Whether a query reads as a path to navigate to rather than a filter.
///
/// An authority reports POSIX paths, and a Windows client would not call
/// `/data/repo` absolute, so the leading separator decides there. `~` means
/// this machine's home and stays a path only for a local browse.
fn query_reads_as_path(query: &str, authority: bool) -> bool {
    if query.is_empty() {
        return false;
    }
    if authority {
        query.starts_with('/')
    } else {
        Path::new(query).is_absolute() || query.starts_with('~')
    }
}

/// Expands a leading `~` in a search query to the user home.
fn expand_query(query: &str, home: Option<&Path>) -> String {
    if query == "~" {
        return home
            .map(|home| home.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    if let Some(rest) = query.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    query.to_string()
}

fn user_home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|home| !home.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory holding one folder, one file and one hidden file.
    fn listing_fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("nested")).expect("nested directory");
        std::fs::write(dir.path().join("notes.txt"), b"x").expect("visible file");
        std::fs::write(dir.path().join(".env"), b"x").expect("hidden file");
        dir
    }

    #[test]
    fn a_directory_listing_hides_files() {
        let dir = listing_fixture();
        let entries = list_entries(dir.path(), false).expect("listing");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["nested"], "the folder picker list is folders");
        assert!(entries[0].is_dir);
    }

    #[test]
    fn a_file_listing_adds_files_after_the_folders() {
        let dir = listing_fixture();
        let entries = list_entries(dir.path(), true).expect("listing");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["nested", "notes.txt"],
            "folders lead, files follow, and a hidden file stays hidden"
        );
        assert!(entries[0].is_dir);
        assert!(!entries[1].is_dir);
    }

    #[test]
    fn breadcrumb_segments_under_home_stay_absolute() {
        let home = Path::new("/home/ada");
        let crumbs = breadcrumb_segments(Path::new("/home/ada/projects/vibex"), Some(home), "Home");
        let targets: Vec<&Path> = crumbs.iter().map(|crumb| crumb.path.as_path()).collect();
        assert_eq!(
            targets,
            vec![
                Path::new("/home/ada"),
                Path::new("/home/ada/projects"),
                Path::new("/home/ada/projects/vibex"),
            ]
        );
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_ref()).collect();
        assert_eq!(labels, vec!["Home", "projects", "vibex"]);
    }

    #[test]
    fn breadcrumb_segments_outside_home_show_full_path() {
        let (outside, home, root_label, root_path) = if cfg!(windows) {
            (
                Path::new(r"C:\media\backup"),
                Path::new(r"C:\Users\ada"),
                r"C:\",
                Path::new(r"C:\"),
            )
        } else {
            (
                Path::new("/media/backup"),
                Path::new("/home/ada"),
                "/",
                Path::new("/"),
            )
        };
        let crumbs = breadcrumb_segments(outside, Some(home), "Home");
        assert!(crumbs.iter().all(|crumb| crumb.path.is_absolute()));
        // The leading filesystem-root crumb ("label /", path /) is present
        // and clickable on paths outside the home fold.
        assert_eq!(crumbs[0].label.as_ref(), root_label);
        assert_eq!(crumbs[0].path, root_path);
        assert_eq!(
            crumbs
                .iter()
                .map(|crumb| crumb.label.as_ref())
                .collect::<Vec<_>>(),
            vec![root_label, "media", "backup"]
        );
    }

    #[test]
    fn breadcrumb_segments_at_home_root_show_single_crumb() {
        let crumbs =
            breadcrumb_segments(Path::new("/home/ada"), Some(Path::new("/home/ada")), "Home");
        assert_eq!(crumbs.len(), 1);
        assert_eq!(crumbs[0].label.as_ref(), "Home");
        assert_eq!(crumbs[0].path, Path::new("/home/ada"));
    }

    #[test]
    fn expand_query_resolves_tilde_forms() {
        let home = Path::new("/home/ada");
        assert_eq!(expand_query("~", Some(home)), "/home/ada");
        assert_eq!(
            expand_query("~/docs", Some(home)),
            home.join("docs").to_string_lossy()
        );
        assert_eq!(expand_query("/opt", Some(home)), "/opt");
        assert_eq!(expand_query("~", None), "");
    }

    #[test]
    fn query_reads_as_path_follows_the_browsed_filesystem() {
        // Local: this machine's absolute paths and its home shorthand.
        let local_absolute = if cfg!(windows) {
            r"C:\opt\vibex"
        } else {
            "/opt/vibex"
        };
        assert!(query_reads_as_path(local_absolute, false));
        assert!(query_reads_as_path("~/docs", false));
        assert!(!query_reads_as_path("", false));
        assert!(!query_reads_as_path("vibex", false));
        // Authority: its POSIX paths stay paths even on a Windows client,
        // while `~` keeps meaning this machine's home and only filters there.
        assert!(query_reads_as_path("/data/repos", true));
        assert!(!query_reads_as_path("~/docs", true));
        assert!(!query_reads_as_path("", true));
        assert!(!query_reads_as_path("repos", true));
    }

    #[test]
    fn breadcrumb_segments_fold_an_authority_root_into_one_crumb() {
        let crumbs = breadcrumb_segments(
            Path::new("/data/repos/vibex"),
            Some(Path::new("/data/repos")),
            "/data/repos",
        );
        assert_eq!(
            crumbs
                .iter()
                .map(|crumb| crumb.path.as_path())
                .collect::<Vec<_>>(),
            vec![Path::new("/data/repos"), Path::new("/data/repos/vibex")]
        );
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_ref()).collect();
        assert_eq!(labels, vec!["/data/repos", "vibex"]);
    }

    #[test]
    fn breadcrumb_segments_at_an_authority_root_show_single_crumb() {
        let crumbs = breadcrumb_segments(Path::new("/data"), Some(Path::new("/data")), "/data");
        assert_eq!(crumbs.len(), 1);
        assert_eq!(crumbs[0].label.as_ref(), "/data");
    }

    #[test]
    fn toggling_a_favorite_leads_with_the_newest_and_removes_on_second_click() {
        let mut favorites = vec![PathBuf::from("/home/ada/vibex")];
        toggle_favorite_path(&mut favorites, PathBuf::from("/home/ada/notes"));
        assert_eq!(
            favorites,
            vec![
                PathBuf::from("/home/ada/notes"),
                PathBuf::from("/home/ada/vibex")
            ]
        );
        // Starring the same directory again unstars it rather than duplicating.
        toggle_favorite_path(&mut favorites, PathBuf::from("/home/ada/notes"));
        assert_eq!(favorites, vec![PathBuf::from("/home/ada/vibex")]);
        // A path already in the list never gains a second entry.
        toggle_favorite_path(&mut favorites, PathBuf::from("/home/ada/vibex"));
        assert!(favorites.is_empty());
        toggle_favorite_path(&mut favorites, PathBuf::from("/home/ada/vibex"));
        assert_eq!(favorites, vec![PathBuf::from("/home/ada/vibex")]);
    }

    #[test]
    fn starred_directories_stay_within_the_rail_budget() {
        let mut favorites = Vec::new();
        for index in 0..PROJECT_DIRECTORY_FAVORITE_LIMIT + 4 {
            toggle_favorite_path(&mut favorites, PathBuf::from(format!("/home/ada/{index}")));
        }
        assert_eq!(favorites.len(), PROJECT_DIRECTORY_FAVORITE_LIMIT);
        // The oldest stars are evicted first, so the newest one survives.
        assert_eq!(
            favorites.first(),
            Some(&PathBuf::from(format!(
                "/home/ada/{}",
                PROJECT_DIRECTORY_FAVORITE_LIMIT + 3
            )))
        );
        assert!(!favorites.contains(&PathBuf::from("/home/ada/0")));
    }

    struct FakeBrowseWorkspaceBackend {
        requested_paths: std::sync::Mutex<Vec<Option<String>>>,
        fail_requested_code: Option<&'static str>,
    }

    impl vibex_backend::WorkspaceBackend for FakeBrowseWorkspaceBackend {
        fn list_workspaces(
            &self,
        ) -> vibex_backend::BackendFuture<'_, Vec<vibex_backend::WorkspaceSummary>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn open_workspace(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::OpenWorkspaceRequest>,
        ) -> vibex_backend::BackendFuture<'_, vibex_backend::WorkspaceSummary> {
            Box::pin(async {
                Err(vibex_backend::BackendError::unsupported(
                    "unused",
                    "unused in directory picker test",
                ))
            })
        }

        fn get_workspace(
            &self,
            _workspace_id: vibex_core::WorkspaceId,
        ) -> vibex_backend::BackendFuture<'_, vibex_backend::WorkspaceSummary> {
            Box::pin(async {
                Err(vibex_backend::BackendError::unsupported(
                    "unused",
                    "unused in directory picker test",
                ))
            })
        }

        fn delete_workspace(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::WorkspaceId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn delete_project(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::ProjectId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn browse_authority_directories(
            &self,
            path: Option<String>,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::RemoteWorkspaceDirectoryListing> {
            self.requested_paths.lock().unwrap().push(path.clone());
            let fail_code = self.fail_requested_code;
            Box::pin(async move {
                if path.is_some()
                    && let Some(code) = fail_code
                {
                    return Err(vibex_backend::BackendError::failed(
                        code,
                        "the requested directory does not exist on the authority host",
                    ));
                }
                Ok(vibex_core::RemoteWorkspaceDirectoryListing {
                    roots: vec!["/home/remote".to_string()],
                    path: "/home/remote".to_string(),
                    parent: Some("/home".to_string()),
                    entries: vec![vibex_core::RemoteWorkspaceDirectoryEntry {
                        name: "projects".to_string(),
                        path: "/home/remote/projects".to_string(),
                    }],
                })
            })
        }
    }

    fn facade_with_workspace(workspace: Arc<dyn vibex_backend::WorkspaceBackend>) -> BackendFacade {
        let disconnected = Arc::new(vibex_backend::DisconnectedBackend);
        BackendFacade::new(
            vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
            disconnected.clone(),
            workspace,
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected,
        )
    }

    #[test]
    fn authority_initial_browse_falls_back_to_default_root_when_initial_path_is_missing() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test tokio runtime");
        let workspace = Arc::new(FakeBrowseWorkspaceBackend {
            requested_paths: std::sync::Mutex::new(Vec::new()),
            fail_requested_code: Some("remote_directory_unavailable"),
        });
        let target = DirectoryBrowseTarget::Authority(facade_with_workspace(workspace.clone()));

        let listing = runtime
            .block_on(target.list(
                Some(PathBuf::from("/home/source-only/missing")),
                false,
                true,
            ))
            .expect("initial browse should fall back to authority default root");

        assert_eq!(listing.path, PathBuf::from("/home/remote"));
        assert_eq!(listing.roots, vec![PathBuf::from("/home/remote")]);
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(
            *workspace.requested_paths.lock().unwrap(),
            vec![Some("/home/source-only/missing".to_string()), None]
        );
    }

    #[test]
    fn authority_explicit_browse_reports_missing_directory_without_falling_back() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test tokio runtime");
        let workspace = Arc::new(FakeBrowseWorkspaceBackend {
            requested_paths: std::sync::Mutex::new(Vec::new()),
            fail_requested_code: Some("remote_directory_unavailable"),
        });
        let target = DirectoryBrowseTarget::Authority(facade_with_workspace(workspace.clone()));

        let error = runtime
            .block_on(target.list(Some(PathBuf::from("/does/not/exist")), false, false))
            .err()
            .expect("explicit navigation must surface missing directory error");

        assert!(error.contains("remote_directory_unavailable"));
        assert_eq!(
            *workspace.requested_paths.lock().unwrap(),
            vec![Some("/does/not/exist".to_string())]
        );
    }

    #[test]
    fn authority_initial_browse_does_not_swallow_non_path_errors() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("test tokio runtime");
        let workspace = Arc::new(FakeBrowseWorkspaceBackend {
            requested_paths: std::sync::Mutex::new(Vec::new()),
            fail_requested_code: Some("transport_disconnected"),
        });
        let target = DirectoryBrowseTarget::Authority(facade_with_workspace(workspace.clone()));

        let error = runtime
            .block_on(target.list(Some(PathBuf::from("/any/path")), false, true))
            .err()
            .expect("transport error must not trigger a fallback RPC");

        assert!(error.contains("transport_disconnected"));
        assert_eq!(
            *workspace.requested_paths.lock().unwrap(),
            vec![Some("/any/path".to_string())]
        );
    }

    #[test]
    fn resolve_local_initial_directory_walks_to_nearest_existing_ancestor_or_default() {
        let dir = tempfile::tempdir().expect("temp dir");
        let existing_parent = dir.path().join("workspace");
        std::fs::create_dir(&existing_parent).expect("create parent");
        let fallback_home = dir.path().join("fallback-home");
        std::fs::create_dir(&fallback_home).expect("create fallback home");

        let missing_child = existing_parent.join("new-a").join("new-b");
        assert_eq!(
            resolve_local_initial_directory(Some(missing_child), fallback_home.clone()),
            existing_parent
        );

        let unrelated_missing = PathBuf::from("/vibex-definitely-nonexistent-root/sub/dir");
        assert_eq!(
            resolve_local_initial_directory(Some(unrelated_missing), fallback_home.clone()),
            fallback_home
        );
    }

    struct EmptyDialogHost;

    impl gpui::Render for EmptyDialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    struct PickerTestFixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        alpha: PathBuf,
        beta: PathBuf,
        dialog: Entity<DirectoryPickerDialog>,
        picked: Arc<std::sync::Mutex<Vec<String>>>,
    }

    fn open_directory_picker_for_test(
        cx: &mut gpui::TestAppContext,
    ) -> (PickerTestFixture, &mut gpui::VisualTestContext) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let alpha = root.join("alpha");
        let beta = root.join("beta");
        std::fs::create_dir(&alpha).expect("create alpha");
        std::fs::create_dir(&beta).expect("create beta");

        cx.update(gpui_component::init);
        cx.update(gpui_tokio::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        // `DirectoryPickerDialog::browse_with_fallback` dispatches directory reads
        // onto Tokio's worker pool, which wakes GPUI from a foreign OS thread.
        cx.executor().allow_parking();

        let picked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let picked_cb = picked.clone();
        let slot: std::rc::Rc<std::cell::RefCell<Option<Entity<DirectoryPickerDialog>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = slot.clone();
        let root_for_open = root.clone();

        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        cx.update(|window, cx| {
            let dialog_view = cx.new(|cx| {
                let on_pick: DirectoryPickHandler = Arc::new(move |path, _, _| {
                    picked_cb.lock().expect("picked lock").push(path);
                    true
                });
                let on_favorites_change: DirectoryFavoritesHandler = Arc::new(|_, _| {});
                DirectoryPickerDialog::new(
                    LocaleMode::En,
                    Some(root_for_open.clone()),
                    Vec::new(),
                    DirectoryBrowseTarget::Local,
                    on_pick,
                    on_favorites_change,
                    window,
                    cx,
                )
            });
            *captured.borrow_mut() = Some(dialog_view.clone());
            let dialog_entity = dialog_view.downgrade();
            window.open_dialog(cx, move |dialog, _, cx| {
                let footer = dialog_entity
                    .update(cx, |picker, cx| picker.render_footer(cx).into_any_element())
                    .unwrap_or_else(|_| div().into_any_element());
                let content_view = dialog_view.clone();
                dialog
                    .title("Choose project directory")
                    .w(px(640.0))
                    .h(px(520.0))
                    .keyboard(false)
                    .on_ok(|_, _, _| false)
                    .overlay(true)
                    .overlay_closable(true)
                    .content(move |content, _, _| {
                        content
                            .min_h_0()
                            .overflow_hidden()
                            .child(content_view.clone())
                    })
                    .footer(footer)
            });
        });

        let dialog = slot
            .borrow()
            .clone()
            .expect("directory picker entity should be created");
        let entries = list_entries(&root, false).expect("list fixture entries");
        cx.update(|_, cx| {
            dialog.update(cx, |picker, cx| {
                picker.browse_task = None;
                picker.drives_task = None;
                picker.browse_root = Some(root.clone());
                picker.selected = Some(root.clone());
                picker.entries = entries;
                picker.active = 0;
                picker.phase = BrowsePhase::Ready;
                cx.notify();
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        (
            PickerTestFixture {
                _dir: dir,
                root,
                alpha,
                beta,
                dialog,
                picked,
            },
            cx,
        )
    }

    #[gpui::test]
    fn enter_descends_into_highlighted_folder_without_closing_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        let (fixture, cx) = open_directory_picker_for_test(cx);
        cx.update(|window, cx| {
            let focus = fixture.dialog.read(cx).search_input.focus_handle(cx);
            assert!(focus.is_focused(window), "search input starts focused");
        });

        cx.simulate_keystrokes("down enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "plain Enter must descend instead of closing the picker dialog"
            );
            assert!(
                fixture.picked.lock().expect("picked lock").is_empty(),
                "plain Enter on a folder must not confirm a pick"
            );
            assert_eq!(
                fixture.dialog.read(cx).retry_target.as_deref(),
                Some(fixture.beta.as_path()),
                "Enter must browse into the highlighted folder"
            );
        });
    }

    #[gpui::test]
    fn secondary_enter_confirms_current_directory_and_closes_dialog(cx: &mut gpui::TestAppContext) {
        let (fixture, cx) = open_directory_picker_for_test(cx);
        let shortcut = cx.update(|_, cx| {
            if cx.platform_info().is_mac() {
                "cmd-enter"
            } else {
                "ctrl-enter"
            }
        });
        cx.simulate_keystrokes(shortcut);
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.update(|window, cx| {
            assert!(
                !window.has_active_dialog(cx),
                "secondary+Enter must close the picker dialog after confirming"
            );
            assert_eq!(
                *fixture.picked.lock().expect("picked lock"),
                vec![fixture.root.to_string_lossy().into_owned()],
                "secondary+Enter must pick the currently browsed directory"
            );
        });
    }

    #[gpui::test]
    fn filtering_resets_active_index_before_enter(cx: &mut gpui::TestAppContext) {
        let (fixture, cx) = open_directory_picker_for_test(cx);

        cx.simulate_keystrokes("down");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|_, cx| {
            assert_eq!(fixture.dialog.read(cx).active, 1);
        });

        cx.simulate_input("alpha");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|_, cx| {
            assert_eq!(
                fixture.dialog.read(cx).active,
                0,
                "changing the filter must reset the highlighted row index"
            );
        });

        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "Enter after filtering must descend into the matched folder"
            );
            assert!(
                fixture.picked.lock().expect("picked lock").is_empty(),
                "Enter after filtering must not confirm a pick"
            );
            assert_eq!(
                fixture.dialog.read(cx).retry_target.as_deref(),
                Some(fixture.alpha.as_path()),
                "Enter after filtering must browse into alpha"
            );
        });
    }
}
