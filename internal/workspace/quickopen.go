package workspace

func (w *Workspace) quickInputView() {
	w.palette.View()
	w.search.dialog.View()
	w.search.recentFiles.View()
}
