package gitui

import (
	"errors"
	"fmt"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
)

const (
	noTagsRow        = "This repository has no tags."
	noRemotesPushMsg = "Your repository has no remotes configured to push to."
)

func (g *Git) openDeleteTag() {
	g.openRefs(refSpec{
		title:       deleteTagTitle,
		placeholder: "Select a tag to delete",
		query:       refQuery{kinds: []branchKind{kindTag}, flat: true},
		emptyRow:    noTagsRow,
		pick:        func(e branchEntry) { g.deleteTag(e.name) },
	})
}

func (g *Git) openDeleteRemoteTag() {
	remotes := g.snap.remotes
	switch len(remotes) {
	case 0:
		g.showError(deleteRemoteTagTitle, errors.New(noRemotesPushMsg))
	case 1:
		g.pickRemoteTag(remotes[0].Name)
	default:
		g.pickRemote(deleteRemoteTagTitle, "Select a remote to delete a tag from", g.pickRemoteTag)
	}
}

func (g *Git) pickRemoteTag(remote string) {
	r := g.repo
	applog.Go(func() {
		tags, err := r.RemoteTags(g.ctx, remote)
		g.post(func() {
			if err != nil {
				g.showError(deleteRemoteTagTitle, err)
				return
			}
			g.openItems(deleteRemoteTagTitle, "Select a remote tag to delete", remoteTagItems(remote, tags, func(name string) { g.deleteRemoteTag(remote, name) }))
		})
	})
}

func remoteTagItems(remote string, tags []git.Tag, pick func(name string)) []pickItem {
	if len(tags) == 0 {
		return []pickItem{{label: fmt.Sprintf("Remote \"%s\" has no tags.", remote), icon: icons.Info}}
	}
	items := make([]pickItem, len(tags))
	for i, tag := range tags {
		items[i] = pickItem{label: tag.Name, description: "Remote tag at " + refShortHash(tag.OID), icon: icons.Tag, run: func() { pick(tag.Name) }}
	}
	return items
}

func (g *Git) deleteRemoteTag(remote, name string) {
	g.deleteRemoteRef("Delete Remote Tag", remote, name)
}
