# Glaze theme store

The themes Glaze Settings offers under **Themes**, served as one JSON file from
`https://themes.glaze.mandrusia.com/v1/index.json`.

To add a theme, put `themes/<id>.toml` here (format in `themes/README.md` at the
root of the repo, with `name`, `author`, `license` and `description` in
`[meta]`), add its id to `store.toml` and open a pull request. The id is
lowercase with dashes. Raise the version in `store.toml` when a theme changes,
people who have it then get an Update button.

```sh
python3 theme-store/build.py > index.json
```

The result goes to the `glaze-themes` bucket as `v1/index.json`, by hand for now.
It is not signed yet.
