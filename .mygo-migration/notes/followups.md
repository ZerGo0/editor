# Follow-ups for later waves
- findwidget: Cmd+F while bar open should refocus/select query; owner of the find action can keep a Ref to the field and call Focus + SetTextSelection (wave5-findwidget notes).
- history: relative times update only on reload; consider a minute clock signal (c.After) if other views show relative times too.
- Editor settings (font, wrap, etc.) applied via host.ConfigureDiff / configure funcs run once per mount: the workspace must expose settings as signals and re-apply via ui.Watch so live setting changes reach open editors, diffs, history.
- host.Buffer(path) should read a signal of open documents so views follow open/close.
- DONE (main): picker.QueryOptions.SelectAll added; finder dialog and recent files use it.
- multidiff/diffs: in MyGo beta.6, setting d.Wrap then d.Refresh() does not re-wrap a mounted diff; it must remount. Check the same for editor.State (word wrap toggle Alt+Z and the wrap settings) in workspace and make toggling work (remount with ui.DynamicOn keyed on the wrap state if needed).
- design/list: when a row remounts between the two clicks of a double click (for example a header whose open state is in the row), clicks() calls OnClick on the second click too. prui restored its old 1 s toggle guard. Check the file tree and the other list users that toggle on OnClick in the e2e/QA pass.
