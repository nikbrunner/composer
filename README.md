# Draft

Draft opens Neovim in a popup so you can edit text and paste it back without sending the message.

Open Draft from your launcher with the cursor in a text field. If Draft can read your selection, it opens that text in normal mode. Otherwise it starts with a blank buffer in insert mode. Your launcher owns the shortcut.

| Key | Action |
| --- | --- |
| `⌘ Return` | Copy, return to the original app, paste at the current cursor or over the selection, then close. |
| `⇧ ⌘ Return` | Copy and close. The macOS clipboard gets both plain Markdown and formatted HTML. |
| `⌘ V` | Paste clipboard text into the current Neovim buffer. |
| `q` in the draft buffer’s normal mode or `⌘ W` | Close. If prompted, press `q` to discard all changes. Any other key cancels. |
| `Esc` | Return to normal mode in Neovim or cancel the discard prompt. |

On macOS, allow Draft in System Settings → Privacy & Security → Accessibility to read selections and paste back. Without access, Draft opens a blank buffer and copies the result. If another app takes the clipboard before Paste, Draft stays open so you can copy again.

Draft checks which app is active. If you switch chats or windows in that app, the text can land there instead. Draft leaves the text on the clipboard if it can't return to the same running app, detects a password field or can't confirm `⌘ V` on your keyboard layout.

Draft always copies the original draft buffer, even after `:new` or `:help`. If another file or unnamed buffer has unsaved changes, save or undo them before you copy or paste back.

Press `Esc` to cancel a pending request if Neovim is waiting for input.

Other desktops are untested. Draft requests a plain text copy there, but the clipboard may clear when Draft exits.

## Configuration

Draft uses a [built-in Neovim config](src/draft.lua) by default. It keeps drafts in memory and skips your personal config and plugins.

### Use your own Neovim config

```sh
draft --config ~/.config/nvim/init.lua
```

This applies to a single launch. To use it every time you press your shortcut, configure your launcher to run that command instead of opening `Draft.app`.

Draft keeps `q` bound to close in the draft buffer. Your config and plugins can read the selected text, so only load code you trust.

## Development

On macOS, `./install.sh` builds, signs and installs `/Applications/Draft.app`. Use the same signing identity across builds so macOS can keep Draft’s Accessibility permission.

### One-time setup

1. Install Rust, Neovim and Xcode.
2. In Xcode → Settings → Apple Accounts, sign in with your Apple Account.
3. Select your team and open Manage Certificates. If you need a certificate, choose + → Apple Development.
4. Run `./install.sh` from the repo.
5. In System Settings → Privacy & Security → Accessibility, allow `/Applications/Draft.app`.

The installer links `~/.local/bin/draft` to the app. Include `~/.local/bin` in your `PATH` to use the command.

### Commands

| Command | What it does |
| --- | --- |
| `./install.sh` | Build, sign and install Draft. Run it again to update the app. |
| `cargo test --locked` | Run the tests with your installed version of Neovim. |
