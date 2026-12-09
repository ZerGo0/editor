package desktop

import (
	"log"
	"strings"

	"github.com/egoist/mygo"
)

func Message(opts mygo.MessageOptions) (mygo.MessageResult, error) {
	if headless == nil {
		return mygo.Dialog.Message(opts)
	}
	button := cancelButton(opts)
	if headless.AcceptDialogs {
		button = 0
	}
	log.Printf("dialog: %q %q buttons %q: answered %d", opts.Message, opts.Detail, opts.Buttons, button)
	return mygo.MessageResult{Button: button, CheckboxChecked: opts.CheckboxChecked}, nil
}

func Error(title, content string) {
	if _, err := Message(mygo.MessageOptions{Type: mygo.MessageError, Message: title, Detail: content}); err != nil {
		log.Printf("error dialog %q: %v", title, err)
	}
}

func Open(opts mygo.OpenDialogOptions) ([]string, error) {
	if headless == nil {
		return mygo.Dialog.Open(opts)
	}
	log.Printf("open dialog: %q: canceled", opts.Title)
	return nil, nil
}

func Save(opts mygo.SaveDialogOptions) (string, error) {
	if headless == nil {
		return mygo.Dialog.Save(opts)
	}
	log.Printf("save dialog: %q: canceled", opts.Title)
	return "", nil
}

func cancelButton(opts mygo.MessageOptions) int {
	if opts.CancelButton != 0 {
		return opts.CancelButton
	}
	for i, b := range opts.Buttons {
		if l := strings.ToLower(b); l == "cancel" || l == "no" {
			return i
		}
	}
	return 0
}
