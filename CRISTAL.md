# Unofficial fork

This is a personal fork of [Herdr](https://github.com/herdrdev/herdr-app), under the same
Apache 2.0 license. It isn't made or supported by the Herdr team: please don't report
problems with these builds to them.

What it changes, one branch each, on top of the release it is named after:

- `backdrop-blur`: `.backdrop_blur(n)` for mods blurs what is under an element (Linux).
- `popover-glass`: a theme with a see-through `popover` gets that blur behind menus,
  dialogs and toasts.

`cristal` holds both, plus this file and the workflow that builds the releases
(`cristal-<Herdr version>-<n>`). `master` follows Herdr's.
