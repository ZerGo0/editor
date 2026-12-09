package desktop

import "github.com/egoist/mygo"

func AddRecentDocument(path string) error {
	if headless == nil {
		return mygo.App.AddRecentDocument(path)
	}
	return nil
}

func ClearRecentDocuments() error {
	if headless == nil {
		return mygo.App.ClearRecentDocuments()
	}
	return nil
}
