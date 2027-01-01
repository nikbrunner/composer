<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png" />
    <img alt="Composer" src="docs/assets/banner-light.png" width="100%" />
  </picture>
</h1>

Composer keeps a Neovim popup ready on macOS. Hide it between edits and pick up where you left off.

Composer requires Neovim 0.13 or newer.

## How it works

Open Composer once from Applications. Press `⌘ W` to hide the blank popup. Composer handles Hyper-D (`⌃ ⌥ ⇧ ⌘ D`) while it’s running. If another app uses Hyper-D, free the shortcut before opening Composer.

1. Place the cursor in a text field or select text to edit.
2. Press Hyper-D. Composer opens your selection in normal mode or a blank draft in insert mode.
3. Write your draft. Press `⌘ Return` to paste it back or `⇧ ⌘ Return` to copy it.

To resume an unfinished draft, press Hyper-D or click Composer in the Dock. Your text, cursor and undo history stay intact.

Composer and Neovim keep running while the popup is hidden. Drafts live in memory, so finish or copy your work before quitting.

## Keymaps

| Key | Action |
| --- | --- |
| `⌃ ⌥ ⇧ ⌘ D` | Open Composer from another app or resume an unfinished draft. |
| `⌘ Return` | Paste back and hide the popup when the footer offers Paste. |
| `⇧ ⌘ Return` | Copy the draft and hide the popup without pasting. |
| `⌘ V` | Paste clipboard text into the current buffer. |
| `⌘ W` or `⌘ H` | Hide the popup and keep your draft. |
| `q` | Hide the popup from normal mode in the draft buffer. |
| `⌘ Q` | Quit Composer and Neovim. Composer asks first if you have unsaved edits. |
| `Esc` | Return to normal mode or cancel a pending request. |

A successful copy or paste clears the draft. To start over without copying, choose File → Discard Draft. At the prompt, press `q` to discard or `Esc` to cancel.

If Composer can’t open a fresh draft, the footer offers to recover text you typed while waiting. Press `⌘ C` to copy the unsent text or `Esc` to discard it.

<details>
<summary>More about selections, pasting and buffers</summary>

### Why does the footer say Copy only?

Opening Composer from Applications or the Dock gives it no paste destination. A resumed draft also shows **Copy only** because the original text field may have changed.

Only Hyper-D reads the selection before Composer takes focus. Reading selected text and pasting back require Accessibility access. When Paste is available, stay in the same chat or window. Composer returns to the original app and pastes wherever the cursor is now.

### What happens if Composer can’t paste?

Your draft stays on the clipboard if Composer can’t return to the original app. The same applies if Composer detects a password field or can’t verify `⌘ V` on your keyboard layout.

If another app changes the clipboard before the paste, Composer stays open so you can copy again.

### What does Composer copy?

Composer copies the original draft buffer, even after `:new` or `:help`. Save or undo changes in other buffers before you copy or paste back.

Copy and Paste put only plain text on the clipboard. Composer preserves Markdown characters, spaces and blank lines. The receiving app may still reformat the text.

Other desktops are untested. The clipboard may clear when Composer exits there.

</details>

## Configuration

Composer uses a [built-in Neovim config](src/draft.lua) by default. It keeps drafts in memory and skips your personal config and plugins.

## Development

On macOS, `./install.sh` builds, signs and installs `/Applications/Composer.app`. Use the same signing identity across builds so macOS can keep Composer’s Accessibility permission.

### One-time setup

1. Install Rust, Neovim and Xcode.
2. In Xcode → Settings → Apple Accounts, sign in with your Apple Account.
3. Select your team and open Manage Certificates. If you need a certificate, choose + → Apple Development.
4. Run `./install.sh` from the repo.
5. In System Settings → Privacy & Security → Accessibility, allow `/Applications/Composer.app`.

### Commands

| Command | What it does |
| --- | --- |
| `./install.sh` | Build, sign and install Composer. Run it again to update the app. |
| `cargo test --locked` | Run the tests with your installed version of Neovim. |
| `cargo test --locked --features resident-test` | On macOS, also check the wake commands and plain text without touching your clipboard. |
| `./tests/resident.sh` | Time a cold launch and ten reopens on macOS. Check selection import and draft recovery after switching fields and canceling Quit. |

The resident test takes keyboard focus. Leave the keyboard and mouse alone while it runs. The terminal needs Accessibility and Screen Recording access. The test opens its own app and Neovim, calls the wake handler directly and closes both when it finishes. You can leave your own Composer running.
