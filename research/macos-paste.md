# Pasting back on macOS

Emacs Anywhere and Helix Anywhere remember the app, then paste where the cursor is when they return. Neither checks that it’s the original field. [Composer](../src/macos.m) follows the same rule and targets the original running app. If focus moves, the draft could land in another chat or replace a different selection.

## What other apps do

- Emacs Anywhere [reads the selection through Accessibility](https://github.com/nohzafk/emacs-anywhere/blob/38664beb5d0a19f34d6fce046396bf087528d636/EmacsAnywhere.spoon/init.lua#L175-L192) and starts blank if it gets no text. On [finish](https://github.com/nohzafk/emacs-anywhere/blob/38664beb5d0a19f34d6fce046396bf087528d636/EmacsAnywhere.spoon/init.lua#L288-L330), it stops if it can’t find the app. Otherwise it copies the edit, asks the app to activate, waits briefly and simulates `⌘ V`.
- Helix Anywhere [simulates `⌘ C` to import the selection](https://github.com/sylvainHellin/helix-anywhere/blob/7253db17021886ac1186e229ca6af6cf93eeab6b/src/edit_session.rs#L60-L74). If the text changed, it [copies the edit and tries to reactivate the app](https://github.com/sylvainHellin/helix-anywhere/blob/7253db17021886ac1186e229ca6af6cf93eeab6b/src/edit_session.rs#L149-L177). It [simulates `⌘ V` globally](https://github.com/sylvainHellin/helix-anywhere/blob/7253db17021886ac1186e229ca6af6cf93eeab6b/src/keystroke.rs#L7-L51) even if it couldn’t identify the app.
- [Raycast](https://developers.raycast.com/api-reference/clipboard) promises to paste at the current cursor or selection in the frontmost app. Its docs don’t say how it does that.
- [Vim Anywhere](https://github.com/cknadler/vim-anywhere/blob/bf405ac5a502c0fdff78ad3c682638b195533619/bin/run#L55-L86) copies the edit and reactivates the previous app. You press Paste yourself.

## How Composer handles focus

Hyper-D lets Composer read the selection before it takes focus. Even a blank draft can paste back when the footer offers Paste. Opening Composer from Applications or the Dock gives you Copy only, as does resuming an unfinished draft.

On `⌘ Return`, Composer copies the text and asks the original app to activate. If the [same app isn’t frontmost](https://developer.apple.com/documentation/appkit/nsworkspace/frontmostapplication) or Composer detects a password field, it leaves the text on the clipboard. If [another app takes the clipboard](../README.md), Composer stays open.

Composer sends `⌘ V` only to that app, once. It never sends Return. [Alfred documents](https://www.alfredapp.com/help/troubleshooting/snippets/) how remapped shortcuts and clipboard managers can interfere. Posting the shortcut doesn’t prove the text landed.

## What’s unknown

These sources don’t tell us whether WhatsApp accepts the shortcut from Composer. That needs a test in WhatsApp.
