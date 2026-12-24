# Development handoff

- **Version:** 2.1.0 in the code: see-through and section views, cuts through many blocks, and combining parts. 2.0.0, the first native Windows version, is the last one published.
- **Approved by the owner (history, not a standing yes):** merging, signing and publishing 2.0.0, and turning the web address into a download page.
- **Settings:** `%APPDATA%\Keymaster` (eframe's storage). Updates: `%LOCALAPPDATA%\Keymaster\updates`.

## Checked

- `tests/shells.rs`: a toy robot of 16 blocks, clicked all over, painted and combined again.
- Geometry tests: planes, limbs, curved seams, every key kind and shape, repair, file formats, damaged files, 60 random cuts.
- By script and mouse: all six tools on the sample dragon; plane cuts on the Stanford dragon (871,306 triangles), Stanford bunny and Utah teapot. Every part came out closed.
- `checks.yml` runs the real `Keymaster.exe` through `scripts/ci/smoke.txt` on Windows for every pull request.

See through draws only the nearest skin as glass, and the keys solid behind it. Section hides one side of a plane and fills the cut with the stencil buffer, so it works on any closed part without changing it. Each part remembers its keys (`Part::keys`) for both.

Speed on 4 cores with a million-triangle ball: repair 2.6 s, cut 0.3 s, keys 4.6 s.

## Known limits

- **Merge shells** is slow on very detailed models. So are keys and **Combine into one** on dense models made of many overlapping shells: about 15 s for a million triangles in 40 shells.
- Combining a model made of many shells melts them into one solid, so **Split loose** no longer finds them.
- Combining after a cut that ran exactly through a row of vertices can leave a film with no thickness inside. It changes nothing in print, but a later key may be refused there.
- A block taken off whole by painting it has no cut face, so it gets no key, and where it was sunk into its neighbor the two parts still overlap.
- Painting a nearly flat patch gives a piece with no thickness; the app says so and refuses.
- 3MF colors and materials are not kept.
- The updater accepts any signature Windows trusts, together with GitHub's digest; it does not pin the signer.
- egui 0.38 needs the icon font not to clash with Inter's own private glyphs, so those were removed from `crates/app/assets/fonts`.

## Why these choices

Rust with egui and wgpu gives one signed file with no runtime to install, Direct3D 12 for dense sculpts, and geometry that can be tested without a window. `manifold-rust` makes the booleans for keys; plain cuts use our own code because it keeps every triangle the cut doesn't touch.
