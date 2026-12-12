package settings

import "encoding/json"

type Kind int

const (
	Bool Kind = iota
	Int
	Number
	String
	Enum
	IntList
	StringList
	JSON
)

type Def struct {
	Key         string
	Title       string
	Description string
	Category    string
	Kind        Kind
	Default     any
	Options     []string
	Labels      map[string]string
	Min, Max    float64
	AppWide     bool
}

const (
	CategoryEditor    = "Text Editor"
	CategoryFiles     = "Files"
	CategorySearch    = "Search"
	CategoryWorkbench = "Workbench"
	CategoryWindow    = "Window"
	CategoryGit       = "Git"
	CategoryDiff      = "Diff Editor"
	CategoryGitHub    = "GitHub Issues"
	CategoryMarkdown  = "Markdown"
)

var Categories = []string{CategoryEditor, CategoryFiles, CategorySearch, CategoryWorkbench, CategoryWindow, CategoryGit, CategoryDiff, CategoryGitHub, CategoryMarkdown}

const (
	FontFamily                       = "editor.fontFamily"
	FontSize                         = "editor.fontSize"
	FontLigatures                    = "editor.fontLigatures"
	ScmInputFontSize                 = "scm.inputFontSize"
	MarkdownFontSize                 = "markdown.preview.fontSize"
	LineHeight                       = "editor.lineHeight"
	TabSize                          = "editor.tabSize"
	InsertSpaces                     = "editor.insertSpaces"
	DetectIndentation                = "editor.detectIndentation"
	WordWrap                         = "editor.wordWrap"
	WordWrapColumn                   = "editor.wordWrapColumn"
	DiffWordWrap                     = "diffEditor.wordWrap"
	LineNumbers                      = "editor.lineNumbers"
	RenderWhitespace                 = "editor.renderWhitespace"
	Rulers                           = "editor.rulers"
	IndentGuides                     = "editor.guides.indentation"
	ScrollBeyondLastLine             = "editor.scrollBeyondLastLine"
	AutoClosingBrackets              = "editor.autoClosingBrackets"
	Folding                          = "editor.folding"
	BracketColors                    = "editor.bracketPairColorization.enabled"
	ControlCharacters                = "editor.renderControlCharacters"
	UnicodeInvisible                 = "editor.unicodeHighlight.invisibleCharacters"
	UnicodeAmbiguous                 = "editor.unicodeHighlight.ambiguousCharacters"
	UnicodeNonBasicASCII             = "editor.unicodeHighlight.nonBasicASCII"
	UnicodeAllowedChars              = "editor.unicodeHighlight.allowedCharacters"
	UnicodeAllowedLocale             = "editor.unicodeHighlight.allowedLocales"
	LineHighlight                    = "editor.renderLineHighlight"
	CursorStyle                      = "editor.cursorStyle"
	AutoSave                         = "files.autoSave"
	AutoSaveDelay                    = "files.autoSaveDelay"
	TrimTrailing                     = "files.trimTrailingWhitespace"
	FinalNewline                     = "files.insertFinalNewline"
	HotExit                          = "files.hotExit"
	Exclude                          = "files.exclude"
	ConfirmDelete                    = "explorer.confirmDelete"
	SearchExclude                    = "search.exclude"
	SearchUseIgnoreFiles             = "search.useIgnoreFiles"
	SearchSmartCase                  = "search.smartCase"
	EnablePreview                    = "workbench.editor.enablePreview"
	ColorTheme                       = "workbench.colorTheme"
	RestoreWindows                   = "window.restoreWindows"
	ZoomLevel                        = "window.zoomLevel"
	AutoDetectContrast               = "window.autoDetectHighContrast"
	GitAutoFetch                     = "git.autofetch"
	GitPullMode                      = "git.pullMode"
	GitConfirmSync                   = "git.confirmSync"
	GitRebaseWhenSync                = "git.rebaseWhenSync"
	GitEnableStatusBarSync           = "git.enableStatusBarSync"
	GitFollowTagsWhenSync            = "git.followTagsWhenSync"
	GitReplaceTagsWhenPull           = "git.replaceTagsWhenPull"
	GitIgnoreRebaseWarning           = "git.ignoreRebaseWarning"
	GitFetchOnPull                   = "git.fetchOnPull"
	GitPruneOnFetch                  = "git.pruneOnFetch"
	GitPullTags                      = "git.pullTags"
	GitAutoStash                     = "git.autoStash"
	GitAllowForcePush                = "git.allowForcePush"
	GitUseForcePushWithLease         = "git.useForcePushWithLease"
	GitUseForcePushIfIncludes        = "git.useForcePushIfIncludes"
	GitConfirmForcePush              = "git.confirmForcePush"
	GitShowPushSuccessNotification   = "git.showPushSuccessNotification"
	GitLogPageSize                   = "git.logPageSize"
	GitDiscardUntrackedToTrash       = "git.discardUntrackedChangesToTrash"
	GitOpenDiffOnClick               = "git.openDiffOnClick"
	GitShowInlineOpenFileAction      = "git.showInlineOpenFileAction"
	GitEnableSmartCommit             = "git.enableSmartCommit"
	GitSuggestSmartCommit            = "git.suggestSmartCommit"
	GitSmartCommitChanges            = "git.smartCommitChanges"
	GitPostCommitCommand             = "git.postCommitCommand"
	GitRememberPostCommitCommand     = "git.rememberPostCommitCommand"
	GitPromptToSaveFilesBeforeCommit = "git.promptToSaveFilesBeforeCommit"
	GitUseEditorAsCommitInput        = "git.useEditorAsCommitInput"
	GitAllowNoVerifyCommit           = "git.allowNoVerifyCommit"
	GitConfirmNoVerifyCommit         = "git.confirmNoVerifyCommit"
	GitAlwaysSignOff                 = "git.alwaysSignOff"
	GitEnableCommitSigning           = "git.enableCommitSigning"
	GitConfirmEmptyCommits           = "git.confirmEmptyCommits"
	GitBlameStatusBarItem            = "git.blame.statusBarItem.enabled"
	GitBlameStatusBarTemplate        = "git.blame.statusBarItem.template"
	GitBlameEditorDecoration         = "git.blame.editorDecoration.enabled"
	GitBlameDecorationTemplate       = "git.blame.editorDecoration.template"
	GitCommitShortHashLength         = "git.commitShortHashLength"
	GitPromptToSaveFilesBeforeStash  = "git.promptToSaveFilesBeforeStash"
	GitDefaultBranchName             = "git.defaultBranchName"
	DiffIgnoreWhitespace             = "diff.ignoreWhitespace"
	DiffShowMoves                    = "diff.showMoves"
	DiffSideBySide                   = "diffEditor.renderSideBySide"
	IssueBranchTitle                 = "githubIssues.issueBranchTitle"
	IssueAssignWorking               = "githubIssues.assignWhenWorking"
	IssueCommitFormat                = "githubIssues.workingIssueFormatScm"
	IssueQueries                     = "githubIssues.queries"
	IssueLinkBranch                  = "githubIssues.linkBranchOnGitHub"
)

const (
	ThemeSystem    = "System"
	ThemeLight     = "Light"
	ThemeDark      = "Dark"
	ThemeHighDark  = "High Contrast Dark"
	ThemeHighLight = "High Contrast Light"

	WrapOff = "off"
	WrapOn  = "on"

	WrapColumn  = "wordWrapColumn"
	WrapBounded = "bounded"
	WrapInherit = "inherit"

	NumbersOn       = "on"
	NumbersOff      = "off"
	NumbersRelative = "relative"

	WhitespaceNone      = "none"
	WhitespaceSelection = "selection"
	WhitespaceTrailing  = "trailing"
	WhitespaceAll       = "all"

	CursorLine      = "line"
	CursorBlock     = "block"
	CursorUnderline = "underline"

	AutoSaveOff         = "off"
	AutoSaveAfterDelay  = "afterDelay"
	AutoSaveFocusChange = "onFocusChange"

	HotExitOff     = "off"
	HotExitOnExit  = "onExit"
	HotExitOnClose = "onExitAndWindowClose"

	PullMerge  = "merge"
	PullRebase = "rebase"
	PullFFOnly = "ff-only"

	SmartCommitAll     = "all"
	SmartCommitTracked = "tracked"

	PostCommitNone = "none"
	PostCommitPush = "push"
	PostCommitSync = "sync"

	SaveBeforeCommitAlways = "always"
	SaveBeforeCommitStaged = "staged"
	SaveBeforeCommitNever  = "never"

	DiffWhitespaceNone        = "none"
	DiffWhitespaceTrim        = "trim"
	DiffWhitespaceIgnore      = "ignore"
	DiffWhitespaceIgnoreBlank = "ignoreBlankLines"

	UnicodeOn        = "true"
	UnicodeOff       = "false"
	UnicodeUntrusted = "inUntrustedWorkspace"
)

const (
	defaultFontSize      = 16
	minFontSize          = 6
	maxFontSize          = 72
	defaultLineHeight    = 1.5
	minLineHeight        = 1
	maxLineHeight        = 3
	defaultTabSize       = 4
	defaultWrapColumn    = 80
	minWrapColumn        = 1
	maxWrapColumn        = 1000
	maxTabSize           = 16
	defaultAutoSaveDelay = 1000
	minAutoSaveDelay     = 100
	maxAutoSaveDelay     = 60000
	maxZoomLevel         = 8
	maxAutoFetchMinutes  = 1440
	defaultLogPageSize   = 300
	minLogPageSize       = 50
	maxLogPageSize       = 5000
	minShortHashLength   = 7
	maxShortHashLength   = 40
)

const (
	DefaultBlameStatusBarTemplate  = "${authorName} (${authorDateAgo})"
	DefaultBlameDecorationTemplate = "${subject}, ${authorName} (${authorDateAgo})"
	blameTemplateVariables         = " Variables: ${hash}, ${hashShort}, ${subject}, ${authorName}, ${authorEmail}, ${authorDate}, ${authorDateAgo}."
)

var Defs = []Def{
	{Key: FontFamily, Title: "Font Family", Description: "Controls the font families of the text editor, separated by commas, for example 'Fira Code', Menlo. The first installed family is used. Empty, or no installed family, uses the bundled OpenMono Nerd.", Category: CategoryEditor, Kind: String, Default: ""},
	{Key: FontSize, Title: "Font Size", Description: "Controls the font size of the text editor, in points.", Category: CategoryEditor, Kind: Int, Default: defaultFontSize, Min: minFontSize, Max: maxFontSize},
	{Key: FontLigatures, Title: "Font Ligatures", Description: "Controls whether the font joins characters such as => and != into one symbol.", Category: CategoryEditor, Kind: Bool, Default: false},
	{Key: LineHeight, Title: "Line Height", Description: "Controls the height of a line as a multiple of the font size.", Category: CategoryEditor, Kind: Number, Default: defaultLineHeight, Min: minLineHeight, Max: maxLineHeight},
	{Key: DetectIndentation, Title: "Detect Indentation", Description: "Controls whether to use the indentation of the language and the file. When off, Tab Size and Insert Spaces apply.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: TabSize, Title: "Tab Size", Description: "Controls the number of columns a tab takes.", Category: CategoryEditor, Kind: Int, Default: defaultTabSize, Min: 1, Max: maxTabSize},
	{Key: InsertSpaces, Title: "Insert Spaces", Description: "Controls whether to insert spaces when Tab is pressed.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: WordWrap, Title: "Word Wrap", Description: "Controls how long lines wrap. Wrap at Column wraps at Word Wrap Column. Bounded wraps at the narrower of the editor width and Word Wrap Column.", Category: CategoryEditor, Kind: Enum, Default: WrapOff, Options: []string{WrapOff, WrapOn, WrapColumn, WrapBounded}, Labels: map[string]string{WrapOff: "Off", WrapOn: "On", WrapColumn: "Wrap at Column", WrapBounded: "Bounded"}},
	{Key: WordWrapColumn, Title: "Word Wrap Column", Description: "Controls the column at which lines wrap when Word Wrap is Wrap at Column or Bounded.", Category: CategoryEditor, Kind: Int, Default: defaultWrapColumn, Min: minWrapColumn, Max: maxWrapColumn},
	{Key: DiffWordWrap, Title: "Diff Editor Word Wrap", Description: "Controls how long lines wrap in diff editors. Inherit uses the Word Wrap setting.", Category: CategoryEditor, Kind: Enum, Default: WrapInherit, Options: []string{WrapOff, WrapOn, WrapInherit}, Labels: map[string]string{WrapOff: "Off", WrapOn: "On", WrapInherit: "Inherit"}},
	{Key: LineNumbers, Title: "Line Numbers", Description: "Controls whether and how line numbers show in the gutter.", Category: CategoryEditor, Kind: Enum, Default: NumbersOn, Options: []string{NumbersOn, NumbersRelative, NumbersOff}, Labels: map[string]string{NumbersOn: "On", NumbersRelative: "Relative", NumbersOff: "Off"}},
	{Key: RenderWhitespace, Title: "Render Whitespace", Description: "Controls where spaces and tabs show as dots and arrows.", Category: CategoryEditor, Kind: Enum, Default: WhitespaceSelection, Options: []string{WhitespaceNone, WhitespaceSelection, WhitespaceTrailing, WhitespaceAll}, Labels: map[string]string{WhitespaceNone: "None", WhitespaceSelection: "Selection", WhitespaceTrailing: "Trailing", WhitespaceAll: "All"}},
	{Key: Rulers, Title: "Rulers", Description: "Controls the columns at which vertical guides show, for example 80, 120.", Category: CategoryEditor, Kind: IntList, Default: []int{}},
	{Key: IndentGuides, Title: "Indent Guides", Description: "Controls whether guides show at each indentation level.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: ScrollBeyondLastLine, Title: "Scroll Beyond Last Line", Description: "Controls whether the editor scrolls until the last line is at the top.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: AutoClosingBrackets, Title: "Auto Closing Brackets", Description: "Controls whether brackets and quotes close as they are typed.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: Folding, Title: "Folding", Description: "Controls whether fold markers show in the gutter.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: BracketColors, Title: "Bracket Pair Colorization", Description: "Controls whether matching brackets are colored by how deep they nest.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: ControlCharacters, Title: "Render Control Characters", Description: "Controls whether control characters, such as the bidirectional text controls of Trojan Source attacks, show as visible marks.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: UnicodeInvisible, Title: "Highlight Invisible Characters", Description: "Controls whether characters that take space or change the text but show nothing, such as zero-width spaces, are boxed.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: UnicodeAmbiguous, Title: "Highlight Ambiguous Characters", Description: "Controls whether characters that look like basic ASCII characters, such as the Cyrillic с, are boxed. Words in one script are left alone.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: UnicodeNonBasicASCII, Title: "Highlight Non-Basic ASCII Characters", Description: "Controls whether every character that is not basic ASCII is boxed. In Untrusted Workspace is off, because every folder is trusted.", Category: CategoryEditor, Kind: Enum, Default: UnicodeUntrusted, Options: []string{UnicodeOn, UnicodeOff, UnicodeUntrusted}},
	{Key: UnicodeAllowedChars, Title: "Allowed Characters", Description: "Controls the characters that are never highlighted, as an object such as {\"с\": true}.", Category: CategoryEditor, Kind: JSON, Default: json.RawMessage("{}")},
	{Key: UnicodeAllowedLocale, Title: "Allowed Locales", Description: "Controls the locales whose letters are not ambiguous, as an object such as {\"ru\": true}. _os is the languages of macOS; _vscode is the language of the app.", Category: CategoryEditor, Kind: JSON, Default: json.RawMessage(`{"_os": true, "_vscode": true}`)},
	{Key: LineHighlight, Title: "Highlight Current Line", Description: "Controls whether the lines that have a cursor are highlighted.", Category: CategoryEditor, Kind: Bool, Default: true},
	{Key: CursorStyle, Title: "Cursor Style", Description: "Controls the shape of the cursor.", Category: CategoryEditor, Kind: Enum, Default: CursorLine, Options: []string{CursorLine, CursorBlock, CursorUnderline}, Labels: map[string]string{CursorLine: "Line", CursorBlock: "Block", CursorUnderline: "Underline"}},
	{Key: AutoSave, Title: "Auto Save", Description: "Controls when modified files save automatically: after a delay, or when the editor loses focus.", Category: CategoryFiles, Kind: Enum, Default: AutoSaveOff, Options: []string{AutoSaveOff, AutoSaveAfterDelay, AutoSaveFocusChange}, Labels: map[string]string{AutoSaveOff: "Off", AutoSaveAfterDelay: "After Delay", AutoSaveFocusChange: "On Focus Change"}},
	{Key: AutoSaveDelay, Title: "Auto Save Delay", Description: "Controls the milliseconds to wait after a change before a file saves, when Auto Save is After Delay.", Category: CategoryFiles, Kind: Int, Default: defaultAutoSaveDelay, Min: minAutoSaveDelay, Max: maxAutoSaveDelay},
	{Key: TrimTrailing, Title: "Trim Trailing Whitespace", Description: "Controls whether spaces and tabs at the end of lines are removed when a file saves.", Category: CategoryFiles, Kind: Bool, Default: false},
	{Key: FinalNewline, Title: "Insert Final Newline", Description: "Controls whether a file ends with a newline when it saves.", Category: CategoryFiles, Kind: Bool, Default: false},
	{Key: HotExit, Title: "Hot Exit", Description: "Controls whether unsaved files are remembered between sessions, so the save prompt is skipped on exit. On Exit applies when the app quits. On Exit and Window Close also applies when a single window closes.", Category: CategoryFiles, Kind: Enum, Default: HotExitOnExit, Options: []string{HotExitOff, HotExitOnExit, HotExitOnClose}, Labels: map[string]string{HotExitOff: "Off", HotExitOnExit: "On Exit", HotExitOnClose: "On Exit and Window Close"}},
	{Key: Exclude, Title: "Excluded Files and Folders", Description: "Controls the glob patterns of files and folders to hide, for example **/node_modules.", Category: CategoryFiles, Kind: StringList, Default: []string{"**/.git", "**/.DS_Store"}},
	{Key: ConfirmDelete, Title: "Confirm Delete", Description: "Controls whether the Explorer asks for confirmation before it deletes a file or folder.", Category: CategoryFiles, Kind: Bool, Default: true},
	{Key: SearchExclude, Title: "Skipped Files and Folders", Description: "Controls the glob patterns of files and folders that Search skips, besides Excluded Files and Folders, for example **/node_modules.", Category: CategorySearch, Kind: StringList, Default: []string{"**/node_modules", "**/bower_components"}},
	{Key: SearchUseIgnoreFiles, Title: "Use Ignore Files", Description: "Controls whether Search skips the files that .gitignore lists when it uses the exclude settings.", Category: CategorySearch, Kind: Bool, Default: true},
	{Key: SearchSmartCase, Title: "Smart Case", Description: "Controls whether Search ignores case when the text has no capital letters, and matches case when it has.", Category: CategorySearch, Kind: Bool, Default: false},
	{Key: ColorTheme, Title: "Color Theme", Description: "Controls the appearance of the windows. System follows the macOS appearance.", Category: CategoryWorkbench, Kind: Enum, Default: ThemeSystem, Options: []string{ThemeSystem, ThemeLight, ThemeDark, ThemeHighDark, ThemeHighLight}, AppWide: true},
	{Key: EnablePreview, Title: "Enable Preview", Description: "Controls whether a single click opens a file in a preview tab, which the next file replaces until you edit or pin it.", Category: CategoryWorkbench, Kind: Bool, Default: true},
	{Key: RestoreWindows, Title: "Restore Windows", Description: "Controls whether the projects of the last session open when the app starts.", Category: CategoryWindow, Kind: Bool, Default: true, AppWide: true},
	{Key: AutoDetectContrast, Title: "Auto Detect High Contrast", Description: "Use a High Contrast theme while macOS Increase Contrast is on.", Category: CategoryWindow, Kind: Bool, Default: true, AppWide: true},
	{Key: ZoomLevel, Title: "Zoom Level", Description: "Controls the zoom of all windows. 0 is 100%, each step up or down zooms 20% larger or smaller.", Category: CategoryWindow, Kind: Int, Default: 0, Min: -maxZoomLevel, Max: maxZoomLevel, AppWide: true},
	{Key: GitAutoFetch, Title: "Autofetch", Description: "Controls the minutes between automatic fetches of all remotes. 0 turns autofetch off.", Category: CategoryGit, Kind: Int, Default: 0, Min: 0, Max: maxAutoFetchMinutes},
	{Key: GitPullMode, Title: "Pull Mode", Description: "Controls how Pull and Update Project join the remote changes.", Category: CategoryGit, Kind: Enum, Default: PullMerge, Options: []string{PullMerge, PullRebase, PullFFOnly}, Labels: map[string]string{PullMerge: "Merge", PullRebase: "Rebase", PullFFOnly: "Fast-Forward Only"}},
	{Key: GitConfirmSync, Title: "Confirm Sync", Description: "Confirm before synchronizing Git repositories.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitRebaseWhenSync, Title: "Rebase When Sync", Description: "Force Git to use rebase when running the sync command.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitEnableStatusBarSync, Title: "Enable Status Bar Sync", Description: "Controls whether the Git Sync command appears in the status bar.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitFollowTagsWhenSync, Title: "Follow Tags When Sync", Description: "Push all annotated tags when running the sync command.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitReplaceTagsWhenPull, Title: "Replace Tags When Pull", Description: "Automatically replace the local tags with the remote tags in case of a conflict when running the pull command.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitIgnoreRebaseWarning, Title: "Ignore Rebase Warning", Description: "Ignores the warning when it looks like the branch might have been rebased when pulling.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitFetchOnPull, Title: "Fetch On Pull", Description: "When enabled, fetch all branches when pulling. Otherwise, fetch just the current one.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitPruneOnFetch, Title: "Prune On Fetch", Description: "Prune when fetching.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitPullTags, Title: "Pull Tags", Description: "Fetch all tags when pulling.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitAutoStash, Title: "Auto Stash", Description: "Stash any changes before pulling and restore them after successful pull.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitAllowForcePush, Title: "Allow Force Push", Description: "Controls whether force push (with or without lease) is enabled.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitUseForcePushWithLease, Title: "Use Force Push With Lease", Description: "Controls whether force pushing uses the safer force-with-lease variant.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitUseForcePushIfIncludes, Title: "Use Force Push If Includes", Description: "Controls whether force pushing uses the safer force-if-includes variant. Note: This setting requires the 'git.useForcePushWithLease' setting to be enabled, and Git version 2.30.0 or later.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitConfirmForcePush, Title: "Confirm Force Push", Description: "Controls whether to ask for confirmation before force-pushing.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitShowPushSuccessNotification, Title: "Show Push Success Notification", Description: "Controls whether to show a notification when a push is successful.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitEnableSmartCommit, Title: "Enable Smart Commit", Description: "Commit all changes when there are no staged changes.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitSuggestSmartCommit, Title: "Suggest Smart Commit", Description: "Suggests to enable smart commit (commit all changes when there are no staged changes).", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitSmartCommitChanges, Title: "Smart Commit Changes", Description: "Control which changes are automatically staged by Smart Commit.", Category: CategoryGit, Kind: Enum, Default: SmartCommitAll, Options: []string{SmartCommitAll, SmartCommitTracked}, Labels: map[string]string{SmartCommitAll: "Automatically stage all changes.", SmartCommitTracked: "Automatically stage tracked changes only."}},
	{Key: GitPostCommitCommand, Title: "Post Commit Command", Description: "Run a git command after a successful commit.", Category: CategoryGit, Kind: Enum, Default: PostCommitNone, Options: []string{PostCommitNone, PostCommitPush, PostCommitSync}, Labels: map[string]string{PostCommitNone: "Don't run any command after a commit.", PostCommitPush: "Run 'git push' after a successful commit.", PostCommitSync: "Run 'git pull' and 'git push' after a successful commit."}},
	{Key: GitRememberPostCommitCommand, Title: "Remember Post Commit Command", Description: "Remember the last git command that ran after a commit.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitPromptToSaveFilesBeforeCommit, Title: "Prompt to Save Files before Commit", Description: "Controls whether Git should check for unsaved files before committing.", Category: CategoryGit, Kind: Enum, Default: SaveBeforeCommitAlways, Options: []string{SaveBeforeCommitAlways, SaveBeforeCommitStaged, SaveBeforeCommitNever}, Labels: map[string]string{SaveBeforeCommitAlways: "Check for any unsaved files.", SaveBeforeCommitStaged: "Check only for unsaved staged files.", SaveBeforeCommitNever: "Disable this check."}},
	{Key: GitUseEditorAsCommitInput, Title: "Use Editor as Commit Input", Description: "Controls whether a full text editor will be used to author commit messages, whenever no message is provided in the commit input box.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitAllowNoVerifyCommit, Title: "Allow No Verify Commit", Description: "Controls whether commits without running pre-commit and commit-msg hooks are allowed.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitConfirmNoVerifyCommit, Title: "Confirm No Verify Commit", Description: "Controls whether to ask for confirmation before committing without verification.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitAlwaysSignOff, Title: "Always Sign Off", Description: "Controls the signoff flag for all commits.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitEnableCommitSigning, Title: "Enable Commit Signing", Description: "Enables commit signing with GPG, X.509, or SSH.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitConfirmEmptyCommits, Title: "Confirm Empty Commits", Description: "Always confirm the creation of empty commits for the 'Git: Commit Empty' command.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitBlameStatusBarItem, Title: "Blame: Status Bar Item", Description: "Controls whether to show blame information in the status bar.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitBlameStatusBarTemplate, Title: "Blame: Status Bar Item Template", Description: "Template for the blame information status bar item." + blameTemplateVariables, Category: CategoryGit, Kind: String, Default: DefaultBlameStatusBarTemplate},
	{Key: GitBlameEditorDecoration, Title: "Blame: Editor Decoration", Description: "Controls whether to show blame information in the editor using editor decorations.", Category: CategoryGit, Kind: Bool, Default: false},
	{Key: GitBlameDecorationTemplate, Title: "Blame: Editor Decoration Template", Description: "Template for the blame information editor decoration." + blameTemplateVariables, Category: CategoryGit, Kind: String, Default: DefaultBlameDecorationTemplate},
	{Key: GitCommitShortHashLength, Title: "Commit Short Hash Length", Description: "Controls the length of the commit short hash.", Category: CategoryGit, Kind: Int, Default: minShortHashLength, Min: minShortHashLength, Max: maxShortHashLength},
	{Key: GitPromptToSaveFilesBeforeStash, Title: "Prompt to Save Files before Stash", Description: "Controls whether Git should check for unsaved files before stashing changes.", Category: CategoryGit, Kind: Enum, Default: SaveBeforeCommitAlways, Options: []string{SaveBeforeCommitAlways, SaveBeforeCommitStaged, SaveBeforeCommitNever}, Labels: map[string]string{SaveBeforeCommitAlways: "Check for any unsaved files.", SaveBeforeCommitStaged: "Check only for unsaved staged files.", SaveBeforeCommitNever: "Disable this check."}},
	{Key: GitDefaultBranchName, Title: "Default Branch Name", Description: "The name of the default branch (example: main, trunk, development) when initializing a new Git repository. When set to empty, the default branch name configured in Git will be used. Note: Requires Git version 2.28.0 or later.", Category: CategoryGit, Kind: String, Default: "main"},
	{Key: GitLogPageSize, Title: "Log Page Size", Description: "Controls the number of commits the Git log loads at a time.", Category: CategoryGit, Kind: Int, Default: defaultLogPageSize, Min: minLogPageSize, Max: maxLogPageSize},
	{Key: GitDiscardUntrackedToTrash, Title: "Discard Untracked Changes to Trash", Description: "Controls whether discarding untracked changes moves the file(s) to the Trash instead of deleting them permanently.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitOpenDiffOnClick, Title: "Open Diff on Click", Description: "Controls whether the diff editor should be opened when clicking a change. Otherwise the regular editor will be opened.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: GitShowInlineOpenFileAction, Title: "Show Inline Open File Action", Description: "Controls whether to show an inline Open File action in the Git changes view.", Category: CategoryGit, Kind: Bool, Default: true},
	{Key: ScmInputFontSize, Title: "Input Font Size", Description: "Controls the font size of the commit message input, in points.", Category: CategoryGit, Kind: Int, Default: defaultFontSize, Min: minFontSize, Max: maxFontSize},
	{Key: DiffIgnoreWhitespace, Title: "Ignore Whitespace", Description: "Controls which whitespace changes diffs hide.", Category: CategoryDiff, Kind: Enum, Default: DiffWhitespaceNone, Options: []string{DiffWhitespaceNone, DiffWhitespaceTrim, DiffWhitespaceIgnore, DiffWhitespaceIgnoreBlank}, AppWide: true, Labels: map[string]string{DiffWhitespaceNone: "None", DiffWhitespaceTrim: "Trailing Whitespace", DiffWhitespaceIgnore: "All Whitespace", DiffWhitespaceIgnoreBlank: "All Whitespace and Blank Lines"}},
	{Key: DiffSideBySide, Title: "Render Side by Side", Description: "Controls whether diffs show side by side or inline (unified). The layout you last chose in a diff overrides it.", Category: CategoryDiff, Kind: Bool, Default: true},
	{Key: DiffShowMoves, Title: "Show Moved Code", Description: "Controls whether blocks of code that moved to another place are marked in a diff.", Category: CategoryDiff, Kind: Bool, Default: true, AppWide: true},
	{Key: IssueBranchTitle, Title: "Issue Branch Title", Description: "Controls the branch name for Start Working on Issue. Variables: ${user} (in lowercase), ${issueNumber}, ${issueTitle}, ${sanitizedIssueTitle}, ${owner}, ${repository}. Empty uses ${user}/issue${issueNumber}.", Category: CategoryGitHub, Kind: String, Default: ""},
	{Key: IssueAssignWorking, Title: "Assign When Working", Description: "Controls whether the issue is assigned to you when you start working on it.", Category: CategoryGitHub, Kind: Bool, Default: true},
	{Key: IssueCommitFormat, Title: "Working Issue Commit Message", Description: "Controls the commit message template while you work on an issue. Variables: ${issueTitle}, ${issueNumber}. Empty uses the issue title and a Fixes line.", Category: CategoryGitHub, Kind: String, Default: ""},
	{Key: IssueQueries, Title: "Queries", Description: "Controls the issue queries of the GitHub view: a list of objects with label, query and an optional groupBy. Empty uses My Issues, Created Issues and Recent Issues.", Category: CategoryGitHub, Kind: JSON, Default: json.RawMessage(nil)},
	{Key: IssueLinkBranch, Title: "Link Branch on GitHub", Description: "Controls whether the issue branch is created on GitHub so that the issue links to it.", Category: CategoryGitHub, Kind: Bool, Default: false},
	{Key: MarkdownFontSize, Title: "Preview Font Size", Description: "Controls the font size of the Markdown preview, in points.", Category: CategoryMarkdown, Kind: Int, Default: defaultFontSize, Min: minFontSize, Max: maxFontSize},
}

func (d *Def) OptionLabel(value string) string {
	if label, ok := d.Labels[value]; ok {
		return label
	}
	return value
}

func DefFor(key string) *Def {
	for i := range Defs {
		if Defs[i].Key == key {
			return &Defs[i]
		}
	}
	return nil
}
