# Release text for modules

This step writes the title and the text of a module's GitHub release, so that
every module's release says the same things in the same words:

> **AI Model Routing (Striatum) 0.1.0**
>
> AI Model Routing decides which AI model and which of your accounts serve each model call that CortexKit makes.
>
> CortexKit installs this for you: run `ck setup`, or `ck upgrade` if you already have it. You don't need to download the files below.
>
> This is an alpha version. It needs CortexKit 0.25.12 or newer.
>
> [What it does and how to set it up](https://docs.cortexkit.io/striatum/)

The plain name and the first sentence come from the module's docs page, and the
CortexKit version from `requires_core` in `release-manifest.json`. The text says
"alpha" for every version below 1.0.0 and for other suffixes than `-beta`, "beta" for
those, and neither for a finished version. A missing
sentence or version stops the release, and so does a docs address that doesn't
answer 200 when a tag is built. A rehearsal without a tag doesn't open the
address, because the page may not be public yet.

## Use it

Run the step after `release-manifest.json` is written:

```yaml
- name: Write the release's title and text
  id: release-text
  uses: cortexkit/commons/.github/actions/release-text@<commit>
  with:
    module-id: striatum
    version: ${{ needs.verify.outputs.version }}
    page: docs/module/striatum.md
    manifest: release-assets/release-manifest.json
    first-version: 0.1.0
    changelog: CHANGELOG.md
```

In the same job, publish with:

```yaml
env:
  TITLE: ${{ steps.release-text.outputs.title }}
  TEXT_FILE: ${{ steps.release-text.outputs.text-file }}
  CHANGELOG_FILE: ${{ steps.release-text.outputs.changelog-file }}
run: |
  files=()
  if [[ -n "$CHANGELOG_FILE" ]]; then files+=("$CHANGELOG_FILE"); fi
  gh release create "$GITHUB_REF_NAME" --verify-tag --draft --title "$TITLE" --notes-file "$TEXT_FILE" "${files[@]}"
```

If another job publishes, upload the folder `release-text` as an artifact. It
holds `title.txt`, `text.md`, and a byte-for-byte copy of `CHANGELOG.md` if supplied.

## `changelog`: What's new

Start `CHANGELOG.md` with `## <version>` and put versions in descending SemVer
order, newest first. Include prereleases as needed, but no build metadata,
dates, or preamble. The newest heading must match the release version exactly;
its bullets become "What's new" in GitHub. Put 1 to 10 `- <text>` bullets under
each heading. Each bullet has 1 to 200 characters of plain text, without links,
images, HTML, control characters, or extra spaces at either end. A single blank
line between sections is optional. Save as UTF-8 without a byte-order mark, with
LF line endings and at most 32 KiB.

Write for the person who uses CortexKit: say what is different for them, with
the most important change first. Leave out things only a developer needs.

Good:

- You can pause notifications while sharing your screen.
- The search box keeps your last query when you reopen the app.

Bad:

- Refactored the notification handler into a separate module.
- Updated the search test fixtures.

Set `first-version` once and leave it there. The first release can omit both
inputs. If it supplies `changelog`, the file must exist, and the action checks
and shows its bullets. Later releases need `changelog` or `changes`, never both.
`changes` is the old way: it takes a Markdown file for just this version, skips
a first-level heading at the top, and is ignored on the first release.

From the action directory, check a file for a release or preview the sections
newer than an installed version and up to an update version:

```sh
python3 changelog.py check CHANGELOG.md --version 0.4.301
python3 changelog.py show CHANGELOG.md --from 0.4.298 --to 0.4.300
```

The recorded `vectors/changelog.json` comes from `cortexkit/entorhinal`. Tests
replay its parser and file requirement cases, not review selection or budgeting.
The release action skips completeness and publish cases: it has no list of
published and withdrawn releases and does not check Catalog package manifests.

## Inputs

| Input | Meaning |
|---|---|
| `module-id` | Module id, such as `striatum`; the docs address is made from it |
| `module-name` | Name in the title; default: the id with a capital letter |
| `version` | Version without the `v` |
| `page` | The module's docs page. It starts with its name as a first-level heading, then a sentence that says what the module does |
| `manifest` | `release-manifest.json` with `requires_core` |
| `first-version` | The module's first public version |
| `changelog` | Path to the cumulative `CHANGELOG.md`; its checked copy is exposed as `changelog-file` |
| `changes` | Old way: Markdown file with this version's changes, instead of `changelog` |
| `docs` | Address of the docs page, if it isn't `https://docs.cortexkit.io/<module-id>/` |
| `check-docs` | `true` or `false`; default: `true` when a tag is built |
| `output` | Folder for `title.txt`, `text.md`, and any `CHANGELOG.md`; default: `release-text` |
