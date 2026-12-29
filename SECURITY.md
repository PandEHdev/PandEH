# Security

## Reporting a problem

Please report anything that could be used to harm someone privately, not in a public issue:
on GitHub, **Security → Report a vulnerability**. If that isn't offered, open an issue that
only says you have a security report, without the details, and you'll be told where to send
them.

Helpful to include: the version (Help → About → Copy version), what happens, and a way to make
it happen, such as a small made-up file. Please don't send real galleries, sign-ins or keys.
**Copy a problem report** in the Activity log leaves out sign-ins, and titles and file names
too unless you turn that off.

PandEH is a hobby project, so there's no promised response time and no bounty. Fixes go into
the newest release; older ones aren't patched.

## What PandEH does

Useful for judging whether something is a problem:

- **The network** is used only by the features you turn on or start: the online lookup,
  downloads, the AI check, installing an upscaler, and looking for a new version of PandEH.
  There is no telemetry.
- **Updates** are looked for only when asked, or once a day if you turn that on, and installed
  only on a click. The zip comes over HTTPS from this repository's releases, and must match the
  SHA-256 GitHub lists for it. That guards against a damaged or swapped download, not against
  someone who can publish releases here; `gh attestation verify` shows where a zip was built.
- **Your GP** on E-Hentai is spent only by Download newer versions by itself, which is off until
  you turn it on and held to the limits you set.
- **Sign-ins and API keys** are kept in the system's credential store (Windows Credential
  Manager), not in the database or the log, and each is sent only to its own site.
- **The browser companion** talks to PandEH on `127.0.0.1` only. Every request needs a random
  key, except for the script's own header (its version, without the key), which the userscript
  manager reads to look for an update. The torrent feed and the install link carry the key in
  their address, so treat those as secret.
- **The AI check** asks the server you set, which is one on your own computer unless you change
  it. With another, the titles, tags and covers being compared are sent there.
- **Upscalers** are separate programs. Each download is one fixed file, checked by its SHA-256
  before anything is unpacked or run.
- **Archives and pictures** are treated as untrusted: nothing is unpacked outside the gallery,
  and page and picture sizes are limited.
- **The launch password** only gates the window. It does not encrypt the library, the database
  or the thumbnails; anyone who can read your files can read those.

## In scope

For example: a gallery, archive, picture or metadata file that runs code, writes outside its
folder or brings PandEH down; a web page that can use the companion's connection without the
key; a sign-in or key that ends up in the log, a problem report or another site's request; a
download that isn't checked.

Not in scope: what someone can do who already runs programs as you on your computer, and
problems in the sites themselves.
