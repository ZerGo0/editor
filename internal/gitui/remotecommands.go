package gitui

var remoteActions = []Action{
	{ID: "git.fetch", Title: "Fetch", Category: category},
	{ID: "git.fetchPrune", Title: "Fetch (Prune)", Category: category},
	{ID: "git.fetchAll", Title: "Fetch From All Remotes", Category: category},
	{ID: "git.pull", Title: "Pull", Category: category},
	{ID: "git.pullRebase", Title: "Pull (Rebase)", Category: category},
	{ID: "git.pullFrom", Title: "Pull from...", Category: category},
	{ID: "git.push", Title: "Push", Category: category},
	{ID: "git.pushForce", Title: "Push (Force)", Category: category},
	{ID: "git.pushTo", Title: "Push to...", Category: category},
	{ID: "git.pushToForce", Title: "Push to... (Force)", Category: category},
	{ID: "git.pushWithTags", Title: "Push (Follow Tags)", Category: category},
	{ID: "git.pushWithTagsForce", Title: "Push (Follow Tags, Force)", Category: category},
	{ID: "git.pushTags", Title: "Push Tags", Category: category},
	{ID: "git.pushPreview", Title: "Push Preview...", Category: category},
	{ID: "git.sync", Title: "Sync", Category: category},
	{ID: "git.syncRebase", Title: "Sync (Rebase)", Category: category},
	{ID: "git.publish", Title: "Publish Branch...", Category: category},
}

func (g *Git) remoteCommands(table map[string]func()) {
	table["git.fetch"] = g.fetch
	table["git.fetchPrune"] = g.fetchPrune
	table["git.fetchAll"] = g.fetchAll
	table["git.pull"] = g.pull
	table["git.pullRebase"] = g.pullRebase
	table["git.pullFrom"] = g.pullFromRemote
	table["git.push"] = g.pushCurrent
	table["git.pushForce"] = func() { g.pushCommand(pushRequest{kind: pushUpstream, force: true}) }
	table["git.pushTo"] = func() { g.pushCommand(pushRequest{kind: pushToRemote}) }
	table["git.pushToForce"] = func() { g.pushCommand(pushRequest{kind: pushToRemote, force: true}) }
	table["git.pushWithTags"] = func() { g.pushCommand(pushRequest{kind: pushFollowTags}) }
	table["git.pushWithTagsForce"] = func() { g.pushCommand(pushRequest{kind: pushFollowTags, force: true}) }
	table["git.pushTags"] = func() { g.pushCommand(pushRequest{kind: pushTags}) }
	table["git.pushPreview"] = g.openPush
	table["git.sync"] = g.syncChanges
	table["git.syncRebase"] = g.syncRebase
	table["git.publish"] = g.publish
}
