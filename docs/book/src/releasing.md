# Releasing

Three crates are published to crates.io, always together and at the same
version. The directory names differ from the package names because `bb-cli`
was already taken. Code still uses the `bb_*` library names.

| Directory | Package on crates.io | Library name |
|-----------|----------------------|--------------|
| `crates/bb-core` | `byte-baker-core` | `bb_core` |
| `crates/bb-cli` | `byte-baker` (installs the `bytebaker` command) | `bb_cli` |
| `crates/bb-macros` | `byte-baker-macros` | `bb_macros` |
| `crates/bb-web` | not published | |

The crates depend on each other at exactly the same version (`=0.1.0`), so a
`byte-baker` release always uses the `byte-baker-core` from the same release.

## Making a release

```sh
mise run tag v0.2.0
```

This task:

1. Checks that you're on `main` with a clean tree, not behind `origin`, and
   that the tag doesn't exist yet.
2. Sets the version in `Cargo.toml` (the workspace version and the `=x.y.z`
   pin between the crates), `Cargo.lock`, and the dependency snippets in the
   docs, then commits "Release v0.2.0". If the version is already 0.2.0, it
   tags the current commit instead.
3. Runs lint, the tests and `mise run release:check`, which packages each crate
   and builds it from the packaged files exactly as crates.io would.
4. Creates the tag, asks for confirmation, and pushes `main` and the tag in a
   single atomic push.

Use `--no-push` to stop after tagging (then
`git push --atomic origin main v0.2.0` when ready), or `--yes` to skip the
question.

If a dependency upgrade or new code needs a newer Rust, raise `rust-version`
in `[workspace.package]` before releasing. The CI job "Minimum Rust version"
builds with exactly that version.

The `Release` workflow (`.github/workflows/release.yml`) then:

1. checks that the tag matches the version, runs lint and tests, and does a
   publishing dry run
2. publishes the three crates in dependency order, skipping any whose version
   is already on crates.io
3. creates a GitHub release, then builds `bytebaker` for Linux (x86-64 and
   arm64, statically linked with musl), macOS (arm64 and x86-64) and Windows
   (x86-64), and attaches each archive with its checksum (`.sha256`)
   (`binaries.yml`). Each archive holds the binary, the README, both licences
   and `THIRD-PARTY-LICENSES.html`, the notices for the crates it is built
   from
4. deploys the landing page (`landing/`), the web UI (at `/app/`) and this
   book (at `/book/`) to GitHub Pages (`pages.yml`), so the site
   always matches the released `bytebaker`. A recipe built in the web UI then never
   uses an operation that the `bytebaker` on crates.io doesn't have.

Each archive is attached as soon as it is built. GitHub sometimes has no
macOS runner free, and the run then ends as failed, but everything else is
already released. Choose **Re-run failed jobs** later to add the missing ones.

To try the binary builds without releasing, run the **Binaries** workflow by
hand: the archives are kept as workflow artifacts. Tick "upload" (with the
release's tag as the ref) to attach them to an existing release instead.

CI builds the site on every push to `main` and every pull request, but
doesn't deploy it. To redeploy without a release (say, after fixing a typo in
the docs), run the **Pages** workflow by hand from the Actions tab. It deploys
the latest release tag unless you name another. A docs fix has to be on that
tag to appear, so it otherwise ships with the next release.

`mise run site` builds the same site into `_site/` locally. It also writes
`sitemap.xml`, listing every page it built (`scripts/sitemap.sh`). Crawlers
only read `robots.txt` at the root of a host, which a project site on
`github.io` doesn't control, so give search engines the sitemap's address
through their own tools, such as Google Search Console.

### Forks and mirrors

The site works at any address, because links within it are relative. A few
places do state its address: the landing page's canonical and Open Graph
tags, the sitemap and the book's 404 page. Set `SITE_URL` to change them all:

```sh
SITE_URL=https://tools.example.com/byte-baker/ mise run site
```

`SITE_URL` also sets where links from `bytebaker share` go, if it's set when
`bytebaker` is built:

```sh
SITE_URL=https://tools.example.com/byte-baker/ cargo install --path crates/bb-cli
```

The app is expected at `app/` under it. `--url` and `BYTEBAKER_APP_URL` (the
app's full address) still override it at run time. For the binaries a fork
releases, add a repository variable called `SITE_URL` (Settings → Secrets and
variables → Actions → Variables).

Then serve `_site/` from that address with any static web server. The sources
aren't changed, so there is nothing to merge when you update. `http://`, ports
and an address with no path all work.

- **A public fork** should set it. Otherwise its pages tell search engines
  that this project's site is the original. The Pages workflow does it for
  you, using the address in the repository's Pages settings (including a
  custom domain).
- **An internal mirror** can leave it unset: the canonical tag then names the
  public site, which is right for a copy.

Links to the source code, releases and crates.io still point to this project.
A fork that publishes its own can change them in `landing/index.html` and
`docs/book/book.toml`.

The release and Pages jobs don't use build caches, because they produce what
users download. Every action is pinned to a commit SHA, and Dependabot proposes
updates a week after each action release.

Versions on crates.io are permanent. A broken release can be *yanked*
(`cargo yank --version 0.2.0 byte-baker`), which stops new projects picking it
up, but it can't be replaced. Fix it and release the next version.

## One-time setup

The workflow uses crates.io
[Trusted Publishing](https://crates.io/docs/trusted-publishing): GitHub proves
which repository and workflow is running, and crates.io issues a short-lived
token. There's no API token stored in GitHub. It can only be configured for
crates that already exist, so the first release is published by hand:

1. Create an API token at <https://crates.io/settings/tokens>, then run
   `cargo login` and `cargo publish --workspace` from a clean checkout of
   `main`.
2. On crates.io, for each of the three crates, open **Settings → Trusted
   Publishing** and add a GitHub publisher with:
   - owner `craftwork4498` and repository `byte-baker`
   - workflow `release.yml`
   - environment `release`
3. In the GitHub repository, create an environment named `release`
   (**Settings → Environments**). To make every publish wait for your approval,
   add yourself as a required reviewer.
4. Allow Pages deployments from release tags. In **Settings → Environments →
   github-pages → Deployment branches and tags**, add a tag rule `v*`.
   Otherwise the deploy step is rejected because the run is for a tag, not
   `main`.
5. Run `mise run tag v0.1.0`. The workflow sees the crates are already
   published, skips that step, and creates the GitHub release.
6. Optionally, delete the API token from step 1.

## `bytebaker build` and published crates

`bytebaker build` compiles recipes against the Byte Baker source tree it was built from. When
`bytebaker` was installed from crates.io there is no source tree, so it uses the
published `byte-baker` and `byte-baker-macros` crates at exactly its own
version instead. `--source DIR` or `BB_SOURCE` points it at a checkout.
