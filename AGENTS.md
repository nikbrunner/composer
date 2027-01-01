# Composer

On macOS, the main agent runs `.agents/hooks/reinstall-composer.sh --plain` from the repo root
before reporting a change to the app. Report any install failure. If Composer is running after an
update, ask the user to finish or copy their draft before quitting and reopening Composer.
Never quit Composer for them, because drafts live in memory.
