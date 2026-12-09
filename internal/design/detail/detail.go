package detail

import (
	"strconv"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	headerShape   = s.Of(s.Width(s.Fill), s.NoShrink(true), s.Padding(token.PadPanel.Px(), token.PadView.Px()), s.Gap(token.GapControl.Px()), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	headerRow     = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px()))
	wrapRow       = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Wrap(true), s.Gap(token.GapControl.Px()))
	busyBar       = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Bottom(0))
	bodyColumn    = s.Of(s.Width(s.Fill), s.Padding(token.PadView.Px()), s.Gap(token.GapSection.Px()))
	centered      = s.Of(s.Grow(1), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center))
	cardShape     = s.Of(s.Width(s.Fill), s.Radius(token.RadiusCard.Px()), s.BorderWidth(token.BorderWidth.Px()))
	cardHead      = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Gap(token.GapControl.Px()), s.Padding(token.GapInline.Px(), token.PadPanel.Px()), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0), s.Radius(token.RadiusCard.Px(), token.RadiusCard.Px(), 0, 0))
	cardBody      = s.Of(s.Width(s.Fill), s.Padding(token.PadPanel.Px()), s.Gap(token.GapControl.Px()))
	trailing      = s.Of(s.Align(s.Center), s.NoShrink(true))
	propertyLabel = s.Of(token.TextLabel.Attr(), s.Width(token.LabelColumnWidth.Px()), s.NoShrink(true))
	fieldColumn   = s.Of(s.Width(s.Fill), s.Gap(token.GapInline.Px()))
	commentShape  = s.Of(s.Width(s.Fill), s.Padding(token.GapControl.Px(), token.PadPanel.Px()), s.Gap(token.GapControl.Px()), s.Radius(token.RadiusCard.Px()), s.BorderWidth(token.BorderWidth.Px()))
	iconWrapRow   = s.Of(s.Width(s.Fill), s.Align(s.Center), s.Wrap(true), s.Gap(token.GapRowIcon.Px()))
	headingNumber = s.Of(token.TextHeading.Attr(), s.SingleLine(true), s.NoShrink(true))
	headingTitle  = s.Of(token.TextHeading.Attr(), s.Grow(1), s.MinWidth(0))
	cardTitle     = s.Of(token.TextStrong.Attr(), s.SingleLine(true))
	activityActor = s.Of(token.TextLabel.Attr(), s.FontWeight(s.Weight(token.WeightSemibold)))
)

type HeaderOptions struct {
	Title   string
	Number  int
	Editor  func()
	Actions func()
	Meta    func()
	Toolbar func()
	Busy    func() bool
}

func Header(o HeaderOptions) ui.Element {
	p := token.Of()
	col := ui.Column().Key("detail-header").Style(headerShape, s.Background(p.Layer.Panel), s.BorderColor(p.Border.Default))
	col.Children(func() {
		ui.Row().Style(headerRow).Children(func() {
			if o.Editor != nil {
				o.Editor()
			} else {
				ui.Text(o.Title).Style(headingTitle, s.TextColor(p.Text.Primary)).Role(ui.RoleHeading).Level(1)
			}
			if o.Number > 0 {
				ui.Text("#"+strconv.Itoa(o.Number)).Style(headingNumber, s.TextColor(p.Text.Secondary))
			}
			if o.Actions != nil {
				action.Toolbar(o.Title).Children(o.Actions)
			}
		})
		if o.Meta != nil {
			ui.Row().Style(wrapRow).Children(o.Meta)
		}
		if o.Toolbar != nil {
			ui.Row().Style(wrapRow).Role(ui.RoleToolbar).Label(o.Title + " Toolbar").Children(o.Toolbar)
		}
		if o.Busy != nil {
			ui.Show(o.Busy, func() { feedback.ProgressBar(o.Title).Style(busyBar) })
		}
	})
	return col
}

func Body(label string, width token.Size, body func()) ui.Element {
	scroll := ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill)).Label(label)
	scroll.Children(func() {
		ui.Column().Style(bodyColumn, s.MaxWidth(width.Px())).Children(body)
	})
	return scroll
}

func Page(body func()) ui.Element {
	p := token.Of()
	return ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(p.Layer.Editor)).Children(body)
}

func Centered(body func()) ui.Element {
	return ui.Column().Style(centered).Children(body)
}

func Loading(label string) ui.Element {
	return Centered(func() { feedback.LoadingPane(label) })
}

func Failed(title string, err error, retry func()) ui.Element {
	return Centered(func() { feedback.Error(title, err, retry) })
}

type CardOptions struct {
	Count   int
	Actions func()
}

func Card(title string, o CardOptions, body func()) ui.Element {
	p := token.Of()
	card := ui.Column().Key("card:"+title).Style(cardShape, s.BorderColor(p.Border.Default)).Role(ui.RoleGroup).Label(title)
	card.Children(func() {
		ui.Row().Style(cardHead, s.Background(p.Layer.Panel), s.BorderColor(p.Border.Default)).Children(func() {
			ui.Text(title).Style(cardTitle, s.TextColor(p.Text.Primary)).Role(ui.RoleHeading).Level(2)
			if o.Count > 0 {
				badge.Count(o.Count, badge.CountOptions{})
			}
			ui.Box().Style(s.Grow(1))
			if o.Actions != nil {
				ui.Row().Style(trailing, s.Gap(token.GapControl.Px())).Children(o.Actions)
			}
		})
		ui.Column().Style(cardBody).Children(body)
	})
	return card
}

func Property(label string, values, action func()) ui.Element {
	p := token.Of()
	return ui.Row().Key("property:" + label).Style(wrapRow).Children(func() {
		ui.Text(label).Style(propertyLabel, s.TextColor(p.Text.Secondary))
		values()
		if action != nil {
			action()
		}
	})
}

func Field(label string, control func()) ui.Element {
	p := token.Of()
	return ui.Column().Key("field:" + label).Style(fieldColumn).Role(ui.RoleGroup).Label(label).Children(func() {
		token.TextLabel.Apply(ui.Text(label)).Style(s.TextColor(p.Text.Secondary))
		control()
	})
}

type CommentOptions struct {
	Author  string
	Verb    string
	Time    string
	Actions func()
}

func Comment(o CommentOptions, body func()) ui.Element {
	p := token.Of()
	card := ui.Column().Style(commentShape, s.BorderColor(p.Border.Default)).Role(ui.RoleArticle).Label(o.Author + " " + o.Verb)
	card.Children(func() {
		ui.Row().Style(iconWrapRow).Children(func() {
			badge.Avatar(o.Author, token.AvatarSize)
			token.TextStrong.WholeText(o.Author).Style(s.TextColor(p.Text.Primary), s.SingleLine(true))
			token.TextLabel.WholeText(o.Verb).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true))
			if o.Time != "" {
				token.TextLabel.WholeText(o.Time).Style(s.TextColor(p.Text.Secondary), s.SingleLine(true))
			}
			ui.Box().Style(s.Grow(1))
			if o.Actions != nil {
				ui.Row().Style(trailing, s.Gap(token.GapTight.Px())).Children(o.Actions)
			}
		})
		if body != nil {
			body()
		}
	})
	return card
}

func Activity(actor, text, when string) ui.Element {
	p := token.Of()
	return ui.Row().Style(iconWrapRow).Children(func() {
		ui.Text(actor).Style(activityActor, s.TextColor(p.Text.Primary))
		ui.Text(text).Style(token.TextLabel.Attr(), s.TextColor(p.Text.Secondary))
		ui.Text(when).Style(token.TextLabel.Attr(), s.TextColor(p.Text.Muted))
	})
}
