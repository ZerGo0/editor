package token

import "github.com/egoist/mygo/style"

type Palette struct {
	Dark     bool
	Layer    Layers
	Text     Texts
	Icon     style.Color
	Accent   Accents
	Control  Controls
	Border   Borders
	List     Lists
	Tab      Tabs
	Bar      Bars
	Menu     Menus
	Badge    Badges
	Key      Keys
	Severity Severities
	Git      GitColors
	Diff     DiffColors
	Syntax   Syntax
	Shadow   style.Color
	Avatar   [avatarColors]style.Color
	OnAvatar style.Color
	skeleton bool
}

type Layers struct {
	TitleBar      style.Color
	ActivityBar   style.Color
	SideBar       style.Color
	Editor        style.Color
	Panel         style.Color
	SectionHeader style.Color
	StatusBar     style.Color
	TabBar        style.Color
	Input         style.Color
	Menu          style.Color
	Widget        style.Color
	QuickInput    style.Color
}

type Texts struct {
	Primary   style.Color
	Strong    style.Color
	Secondary style.Color
	Muted     style.Color
	Disabled  style.Color
	Link      style.Color
	Selection style.Color
}

type Accents struct {
	Base  style.Color
	Hover style.Color
	Text  style.Color
	Focus style.Color
}

type Controls struct {
	Hover              style.Color
	Pressed            style.Color
	Toggled            style.Color
	ToggleActive       style.Color
	ToggleActiveBorder style.Color
	ButtonBorder       style.Color
	Secondary          style.Color
	SecondaryHover     style.Color
	SecondaryText      style.Color
	Checkbox           style.Color
	Scrollbar          style.Color
}

type Borders struct {
	Default style.Color
	Input   style.Color
	Widget  style.Color
	Section style.Color
}

type Lists struct {
	Hover                    style.Color
	ActiveSelection          style.Color
	ActiveSelectionText      style.Color
	ActiveSelectionSecondary style.Color
	InactiveSelection        style.Color
	FocusOutline             style.Color
	Drop                     style.Color
	Highlight                style.Color
	FocusHighlight           style.Color
	IndentGuide              style.Color
	PickSelection            style.Color
	PickSelectionText        style.Color
	PickHighlight            style.Color
	SelectionOutline         style.Color
	HoverOutline             style.Color
}

type Tabs struct {
	Active          style.Color
	Inactive        style.Color
	Hover           style.Color
	Border          style.Color
	ActiveBorderTop style.Color
	ActiveText      style.Color
	InactiveText    style.Color
}

type Bars struct {
	StatusText          style.Color
	StatusHover         style.Color
	CommandCenter       style.Color
	CommandCenterHover  style.Color
	CommandCenterBorder style.Color
	ActivityActive      style.Color
	ActivityInactive    style.Color
	ActivityIndicator   style.Color
}

type Menus struct {
	Selection     style.Color
	SelectionText style.Color
	Separator     style.Color
	Border        style.Color
}

type Badges struct {
	Background style.Color
	Text       style.Color
	Accent     style.Color
	AccentText style.Color
}

type Keys struct {
	Background style.Color
	Border     style.Color
	Bottom     style.Color
	Text       style.Color
}

type Severities struct {
	Error             style.Color
	Warning           style.Color
	Info              style.Color
	Success           style.Color
	ErrorBackground   style.Color
	ErrorBorder       style.Color
	WarningBackground style.Color
	WarningBorder     style.Color
	InfoBackground    style.Color
	InfoBorder        style.Color
}

type GitColors struct {
	Added     style.Color
	Modified  style.Color
	Deleted   style.Color
	Renamed   style.Color
	Untracked style.Color
	Ignored   style.Color
	Conflict  style.Color
	Submodule style.Color
}

type GitStatus uint8

const (
	GitNone GitStatus = iota
	GitAdded
	GitModified
	GitDeleted
	GitRenamed
	GitUntracked
	GitIgnored
	GitConflict
	GitSubmodule
	GitCopied
)

type gitStatusText struct{ letter, name string }

var gitStatusTexts = map[GitStatus]gitStatusText{
	GitAdded:     {"A", "Added"},
	GitModified:  {"M", "Modified"},
	GitDeleted:   {"D", "Deleted"},
	GitRenamed:   {"R", "Renamed"},
	GitUntracked: {"U", "Untracked"},
	GitIgnored:   {"I", "Ignored"},
	GitConflict:  {"!", "Conflict"},
	GitSubmodule: {"S", "Submodule"},
	GitCopied:    {"C", "Copied"},
}

func (s GitStatus) Letter() string { return gitStatusTexts[s].letter }

func (s GitStatus) Name() string { return gitStatusTexts[s].name }

func (p *Palette) GitColor(s GitStatus) style.Color {
	switch s {
	case GitAdded, GitCopied:
		return p.Git.Added
	case GitModified:
		return p.Git.Modified
	case GitDeleted:
		return p.Git.Deleted
	case GitRenamed:
		return p.Git.Renamed
	case GitUntracked:
		return p.Git.Untracked
	case GitIgnored:
		return p.Git.Ignored
	case GitConflict:
		return p.Git.Conflict
	case GitSubmodule:
		return p.Git.Submodule
	}
	return p.Text.Primary
}

type DiffColors struct {
	InsertedLine   style.Color
	RemovedLine    style.Color
	InsertedText   style.Color
	RemovedText    style.Color
	GutterAdded    style.Color
	GutterModified style.Color
	GutterDeleted  style.Color
}

func (p *Palette) Fill(hovered, pressed bool) style.Color {
	switch {
	case pressed:
		return p.Control.Pressed
	case hovered:
		return p.Control.Hover
	}
	return style.Transparent
}

func (p *Palette) Tone(t Tone) style.Color {
	switch t {
	case ToneError:
		return p.Severity.Error
	case ToneWarning:
		return p.Severity.Warning
	case ToneInfo:
		return p.Severity.Info
	case ToneSuccess:
		return p.Severity.Success
	}
	return p.Text.Secondary
}

func (p *Palette) AvatarColor(name string) style.Color {
	var h uint32
	for _, r := range name {
		h = h*avatarHashPrime + uint32(r)
	}
	return p.Avatar[h%avatarColors]
}

type Tone uint8

const (
	ToneNeutral Tone = iota
	ToneInfo
	ToneSuccess
	ToneWarning
	ToneError
)

func (t Tone) String() string {
	switch t {
	case ToneInfo:
		return "info"
	case ToneSuccess:
		return "success"
	case ToneWarning:
		return "warning"
	case ToneError:
		return "error"
	}
	return "neutral"
}
