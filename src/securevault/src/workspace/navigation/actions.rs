use gpui_kit::OperatingSystem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Workspace,
    Editor,
    Tree,
    Search,
    Picker,
    Dialog,
    Ime,
}

#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub focus: Focus,
    pub enabled: &'a dyn Fn(Action) -> bool,
}

impl Context<'_> {
    pub fn allows(self, action: Action) -> bool {
        action.scope().contains(self.focus) && (self.enabled)(action)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Workspace,
    Editor,
    Tree,
    Find,
    Search,
}

impl Scope {
    pub(super) fn contains(self, focus: Focus) -> bool {
        match self {
            Self::Workspace => matches!(focus, Focus::Workspace | Focus::Editor | Focus::Tree),
            Self::Editor => focus == Focus::Editor,
            Self::Tree => focus == Focus::Tree,
            Self::Find => matches!(focus, Focus::Search | Focus::Editor),
            Self::Search => focus == Focus::Search,
        }
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        [Focus::Editor, Focus::Tree, Focus::Search, Focus::Workspace]
            .into_iter()
            .any(|f| self.contains(f) && other.contains(f))
    }
}

macro_rules! catalog {
    ($($action:ident $namespace:ident $scope:ident $mac:literal $windows:literal $linux:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $($action,)* }

        impl Action {
            pub const ALL: &'static [Self] = &[$(Self::$action,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(Self::$action => concat!(stringify!($namespace), "::", stringify!($action)),)*
                }
            }

            pub(super) fn scope(self) -> Scope {
                match self { $(Self::$action => Scope::$scope,)* }
            }

            pub fn defaults(self, os: OperatingSystem) -> &'static str {
                let index = match os {
                    OperatingSystem::Mac => 0,
                    OperatingSystem::Windows => 1,
                    OperatingSystem::Linux => 2,
                    _ => return "",
                };
                match self { $(Self::$action => [$mac, $windows, $linux][index],)* }
            }
        }
    };
}

catalog! {
    QuickOpen secure_vault Workspace "cmd-p" "ctrl-p" "ctrl-p";
    CommandPalette secure_vault Workspace "cmd-shift-p" "ctrl-shift-p|f1" "ctrl-shift-p|f1";
    GoToLine secure_vault Editor "ctrl-g" "ctrl-g" "ctrl-g";
    GoBack pane Editor "ctrl--" "alt-left|alt--" "ctrl-alt--";
    GoForward pane Editor "ctrl-_" "alt-right|alt-=" "ctrl-alt-_";
    ProjectSearch secure_vault Workspace "cmd-shift-f" "ctrl-shift-f" "ctrl-shift-f";
    NewFile secure_vault Workspace "cmd-n" "ctrl-n" "ctrl-n";
    OpenPath secure_vault Workspace "cmd-o" "ctrl-o" "ctrl-o";
    OpenFolder secure_vault Workspace "" "ctrl-k ctrl-o" "ctrl-k ctrl-o";
    AddFolderToProject workspace Workspace "cmd-shift-a" "ctrl-shift-a" "ctrl-shift-a";
    Save workspace Editor "cmd-s" "ctrl-s" "ctrl-s";
    SaveAs workspace Editor "cmd-shift-s" "ctrl-shift-s" "ctrl-shift-s";
    SaveAll workspace Workspace "cmd-alt-s" "ctrl-k s" "ctrl-alt-s";
    ReopenWithEncoding editor Editor "cmd-k n" "ctrl-k n" "ctrl-k n";
    FocusBanner file_conflict Editor "f6" "f6" "f6";
    ReloadFromDisk file_conflict Editor "" "" "";
    OverwriteOnDisk file_conflict Editor "" "" "";
    Recreate file_conflict Editor "" "" "";
    CloseTab secure_vault Editor "cmd-w" "ctrl-w|ctrl-f4" "ctrl-w|ctrl-f4";
    CloseWindow workspace Workspace "cmd-shift-w" "ctrl-shift-w|alt-f4" "ctrl-shift-w";
    Quit zed Workspace "cmd-q" "ctrl-q" "ctrl-q";
    OpenSettings secure_vault Workspace "cmd-," "ctrl-," "ctrl-,";
    OpenKeymap secure_vault Workspace "cmd-k cmd-s" "ctrl-k ctrl-s" "ctrl-k ctrl-s";
    Help secure_vault Workspace "" "" "";
    About secure_vault Workspace "" "" "";
    ImportTheme secure_vault Workspace "" "" "";
    SystemMode secure_vault Workspace "" "" "";
    LightMode secure_vault Workspace "" "" "";
    DarkMode secure_vault Workspace "" "" "";
    ToggleSidebar secure_vault Workspace "cmd-b" "ctrl-b" "ctrl-b";
    SplitRight secure_vault Editor "" "ctrl-\\" "ctrl-\\";
    SplitDown secure_vault Editor "" "ctrl-k down" "ctrl-k down";
    NextTab secure_vault Editor "alt-cmd-right|ctrl-tab" "ctrl-pagedown|ctrl-tab" "ctrl-pagedown|ctrl-tab";
    PreviousTab secure_vault Editor "alt-cmd-left|ctrl-shift-tab" "ctrl-pageup|ctrl-shift-tab" "ctrl-pageup|ctrl-shift-tab";
    PreviewMarkdown secure_vault Editor "cmd-shift-v" "ctrl-shift-v" "ctrl-shift-v";
    ToggleWhitespace secure_vault Editor "" "" "";
    ToggleWrap secure_vault Editor "cmd-k z" "ctrl-k z" "ctrl-k z";
    Fold editor Editor "alt-cmd-[" "ctrl-shift-[" "ctrl-{";
    UnfoldLines editor Editor "alt-cmd-]" "ctrl-shift-]" "ctrl-}";
    ZoomIn secure_vault Editor "cmd-=" "ctrl-=" "ctrl-=";
    ZoomOut secure_vault Editor "cmd--" "ctrl--" "ctrl--";
    ResetZoom secure_vault Editor "cmd-0" "ctrl-0" "ctrl-0";
    Undo editor Editor "cmd-z" "ctrl-z" "ctrl-z";
    Redo editor Editor "cmd-shift-z" "ctrl-y|ctrl-shift-z" "ctrl-shift-z|ctrl-y";
    Cut editor Editor "cmd-x" "ctrl-x" "ctrl-x";
    Copy editor Editor "cmd-c" "ctrl-c" "ctrl-c";
    Paste editor Editor "cmd-v" "ctrl-v" "ctrl-v";
    SelectAll editor Editor "cmd-a" "ctrl-a" "ctrl-a";
    SelectLine secure_vault Editor "cmd-l" "ctrl-l" "ctrl-l";
    NextOccurrence secure_vault Editor "cmd-d" "ctrl-d" "ctrl-d";
    PreviousOccurrence secure_vault Editor "ctrl-cmd-d" "ctrl-shift-f3" "ctrl-shift-up";
    AddCursorAbove editor Editor "cmd-ctrl-p" "ctrl-alt-up" "shift-alt-up";
    AddCursorBelow editor Editor "cmd-ctrl-n" "ctrl-alt-down" "shift-alt-down";
    DeleteLines secure_vault Editor "cmd-shift-k" "ctrl-shift-k" "ctrl-shift-k";
    MoveLinesUp secure_vault Editor "alt-up" "alt-up" "alt-up";
    MoveLinesDown secure_vault Editor "alt-down" "alt-down" "alt-down";
    DuplicateLinesUp secure_vault Editor "alt-shift-up" "shift-alt-up" "ctrl-alt-shift-up";
    DuplicateLinesDown secure_vault Editor "alt-shift-down" "shift-alt-down" "ctrl-alt-shift-down";
    ToggleComment secure_vault Editor "cmd-/" "ctrl-/" "ctrl-/";
    Indent editor Editor "cmd-]" "ctrl-]" "ctrl-]";
    Outdent editor Editor "cmd-[" "ctrl-[" "ctrl-[";
    OpenFind secure_vault Editor "cmd-f" "ctrl-f" "ctrl-f";
    OpenReplace secure_vault Editor "alt-cmd-f" "ctrl-h" "ctrl-h";
    OpenFindInSelection secure_vault Editor "alt-cmd-l" "" "";
    UseSelectionForFind secure_vault Editor "cmd-e" "" "";
    FindNext secure_vault Find "cmd-g" "f3" "f3";
    FindPrevious secure_vault Find "cmd-shift-g" "shift-f3" "shift-f3";
    ToggleFindCase secure_vault Find "alt-cmd-c" "alt-c" "alt-c";
    ToggleFindWord secure_vault Find "alt-cmd-w" "alt-w" "alt-w";
    ToggleFindRegex secure_vault Find "alt-cmd-x" "alt-r" "alt-r";
    SelectFindMatches secure_vault Search "alt-enter" "alt-enter" "alt-enter";
    FindNewline secure_vault Search "ctrl-enter" "" "";
    ReplaceNext search Search "" "" "";
    ReplaceAll search Search "cmd-enter" "ctrl-alt-enter" "ctrl-alt-enter";
    ToggleIncludeIgnored search Search "cmd-shift-i" "ctrl-shift-i" "ctrl-shift-i";
    NewDirectory project_panel Tree "alt-cmd-n" "alt-n" "alt-ctrl-n";
    Rename project_panel Tree "enter|f2" "f2|enter" "f2|enter";
    Trash project_panel Tree "cmd-backspace" "delete" "delete";
    Delete project_panel Tree "cmd-delete" "shift-delete" "shift-delete";
    CutEntry project_panel Tree "cmd-x" "ctrl-x" "ctrl-x";
    CopyEntry project_panel Tree "cmd-c" "ctrl-c" "ctrl-c";
    PasteEntry project_panel Tree "cmd-v" "ctrl-v" "ctrl-v";
    Duplicate project_panel Tree "cmd-d" "" "";
    MoveTo project_panel Tree "" "" "";
    ImportFiles project_panel Tree "" "" "";
    ImportFolder project_panel Tree "" "" "";
    RevealInFileManager project_panel Tree "alt-cmd-r" "ctrl-alt-r" "alt-ctrl-r";
}
