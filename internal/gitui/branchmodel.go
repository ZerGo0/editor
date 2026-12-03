package gitui

import (
	"sort"
	"strings"

	"github.com/ZerGo0/editor/internal/fuzzy"
	"github.com/ZerGo0/editor/internal/git"
)

type branchKind int

const (
	kindLocal branchKind = iota
	kindRemote
	kindTag
	kindHead
)

const (
	groupLocalTitle  = "branches"
	groupRemoteTitle = "remote branches"
	groupTagsTitle   = "tags"
	upstreamNote     = "(upstream)"
)

var allRefKinds = []branchKind{kindLocal, kindRemote, kindTag}

type branchEntry struct {
	header bool
	title  string
	group  string
	kind   branchKind
	name   string
	note   string
	branch git.Branch
	tag    git.Tag
}

func (e branchEntry) key() string {
	if e.header {
		return "h:" + e.title
	}
	return e.group + ":" + e.name
}

func (e branchEntry) oid() string {
	if e.kind == kindTag {
		return e.tag.OID
	}
	return e.branch.OID
}

type refQuery struct {
	text     string
	kinds    []branchKind
	skip     map[string]bool
	head     string
	upstream string
	flat     bool
}

func buildBranchEntries(branches []git.Branch, tags []git.Tag, q refQuery) []branchEntry {
	var locals, remotes []git.Branch
	for _, b := range branches {
		switch {
		case strings.HasSuffix(b.Name, "/HEAD") || q.skip[b.Name]:
		case b.Remote:
			remotes = append(remotes, b)
		default:
			locals = append(locals, b)
		}
	}
	sort.SliceStable(locals, func(i, j int) bool { return locals[i].Time.After(locals[j].Time) })
	sort.SliceStable(remotes, func(i, j int) bool { return remotes[i].Time.After(remotes[j].Time) })
	var shownTags []git.Tag
	for _, t := range tags {
		if !q.skip[t.Name] {
			shownTags = append(shownTags, t)
		}
	}
	sort.SliceStable(shownTags, func(i, j int) bool { return shownTags[i].Time.After(shownTags[j].Time) })
	query := strings.TrimSpace(q.text)
	var out []branchEntry
	if q.head != "" {
		out = append(out, branchEntry{kind: kindHead, name: headRev, branch: git.Branch{OID: q.head}})
	}
	if q.upstream != "" {
		for _, b := range branches {
			if b.Remote && b.Name == q.upstream && len(matchOrder(query, 1, func(int) string { return b.Name })) == 1 {
				out = append(out, branchEntry{kind: kindRemote, name: b.Name, note: upstreamNote, branch: b})
			}
		}
	}
	addBranches := func(title string, list []git.Branch, kind branchKind) {
		idx := matchOrder(query, len(list), func(i int) string { return list[i].Name })
		if len(idx) == 0 {
			return
		}
		if !q.flat {
			out = append(out, branchEntry{header: true, title: title})
		}
		for _, i := range idx {
			out = append(out, branchEntry{group: title, kind: kind, name: list[i].Name, branch: list[i]})
		}
	}
	for _, kind := range q.kinds {
		switch kind {
		case kindLocal:
			addBranches(groupLocalTitle, locals, kindLocal)
		case kindRemote:
			addBranches(groupRemoteTitle, remotes, kindRemote)
		case kindTag:
			idx := matchOrder(query, len(shownTags), func(i int) string { return shownTags[i].Name })
			if len(idx) > 0 && !q.flat {
				out = append(out, branchEntry{header: true, title: groupTagsTitle})
			}
			for _, i := range idx {
				out = append(out, branchEntry{group: groupTagsTitle, kind: kindTag, name: shownTags[i].Name, tag: shownTags[i]})
			}
		}
	}
	return out
}

func matchOrder(query string, n int, text func(int) string) []int {
	if query == "" {
		idx := make([]int, n)
		for i := range idx {
			idx[i] = i
		}
		return idx
	}
	res := fuzzy.Filter(query, n, text)
	idx := make([]int, len(res))
	for i, r := range res {
		idx[i] = r.Index
	}
	return idx
}
