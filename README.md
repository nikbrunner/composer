<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png" />
    <img alt="Composer" src="docs/assets/banner-light.png" width="100%" />
  </picture>
</h1>

Composer lets you write in a Neovim popup on macOS. It pastes your draft back into the original app without sending it.

## How it works

1. Place the cursor in a text field or select the text you want to edit.
2. Open Composer with the shortcut you set in your launcher.
3. Edit your selection or write a new draft.
4. Press `⌘ Return` to paste your draft at the cursor or replace the selection.

Stay in the same chat or window while you write. Composer returns to the original app, but it pastes wherever the cursor is now.

## Keymaps

| Key | Action |
| --- | --- |
| `⌘ Return` | Paste the draft back and close. |
| `⇧ ⌘ Return` | Copy the draft and close without pasting. |
| `⌘ V` | Paste clipboard text into the current buffer. |
| `⌘ W` | Close Composer. |
| `q` | Close Composer from normal mode in the draft buffer. |
| `Esc` | Return to normal mode or cancel a pending request. |

At the discard prompt, press `q` to discard all changes. Any other key cancels.

<details>
<summary>More about selections, pasting and buffers</summary>

### Why does Composer open a blank buffer?

Composer opens selected text in normal mode. If it can’t read a selection, it opens a blank buffer in insert mode.

On macOS, allow Composer in System Settings → Privacy & Security → Accessibility. Without access, Composer can’t read your selection or paste back. You can still copy your draft.

### What happens if Composer can’t paste?

Your draft stays on the clipboard if Composer can’t return to the original app. The same applies if Composer detects a password field or can’t verify `⌘ V` on your keyboard layout.

If another app changes the clipboard before the paste, Composer stays open so you can copy again.

### What does Composer copy?

Composer copies the original draft buffer, even after `:new` or `:help`. Save or undo changes in other buffers before you copy or paste back.

On macOS, the clipboard holds both plain Markdown and formatted HTML. Other desktops are untested. Composer requests a plain text copy there, but the clipboard may clear when Composer exits.

</details>

## Configuration

Composer uses a [built-in Neovim config](src/draft.lua) by default. It keeps drafts in memory and skips your personal config and plugins.

### Use your own Neovim config

```sh
composer --config ~/.config/nvim/init.lua
```

This applies to a single launch. To use it every time you press your shortcut, configure your launcher to run that command instead of opening `Composer.app`.

Composer keeps `q` bound to close in the draft buffer. Your config and plugins can read the selected text, so only load code you trust.

## Development

On macOS, `./install.sh` builds, signs and installs `/Applications/Composer.app`. Use the same signing identity across builds so macOS can keep Composer’s Accessibility permission.

The installer stops if another `composer` command, such as PHP Composer, is on your `PATH`.

Upgrading from Draft? Point your Raycast shortcut at `/Applications/Composer.app` after installation. The installer leaves `Draft.app` and `~/.local/bin/draft` in place.

### One-time setup

1. Install Rust, Neovim and Xcode.
2. In Xcode → Settings → Apple Accounts, sign in with your Apple Account.
3. Select your team and open Manage Certificates. If you need a certificate, choose + → Apple Development.
4. Run `./install.sh` from the repo.
5. In System Settings → Privacy & Security → Accessibility, allow `/Applications/Composer.app`.

The installer links `~/.local/bin/composer` to the app. Include `~/.local/bin` in your `PATH` to use the command.

### Commands

| Command | What it does |
| --- | --- |
| `./install.sh` | Build, sign and install Composer. Run it again to update the app. |
| `cargo test --locked` | Run the tests with your installed version of Neovim. |
