---
name: lightcraft-classic
description: Edit, mask, cull, import and export photos in LightCraft Classic (the Lightroom Classic-style app on this Mac) through its connector, in the owner's own editing style. Use whenever the user asks to edit or grade photos, make a sky/subject/people/landscape mask, blur a background, apply or import presets or profiles, bring in a Lightroom catalog, stack exposure brackets and merge them to HDR (real estate shoots), export photos, or asks about their editing habits, trends or style; also when they say LightCraft, LCC, "my Lightroom clone" or "the Classic app".
---

# LightCraft Classic

LightCraft Classic is a local Lightroom Classic-style raw developer. Its connector is the `lightcraft-classic` MCP server (tools `mcp__lightcraft-classic__*`). Everything, including the AI models, runs on this Mac; the app uploads nothing.

## Start of every session

1. `classic_status`: what is installed (model packs, which one-click masks work, Lens Blur depth) and how many photos the library holds. The initialize instructions end with `Backend:`; it says whether calls go to the open window or to the library without a window.
2. `editing_style`: how the owner edits. Read it before touching a slider. Pass `history: true` when the question is about trends.
3. `query_photos` then `select_photos` (or pass `id`) to pick what to work on.

If a tool says the library is in use, the app is open with its connector switch off: ask the owner to turn on Help ▸ Setup Assistant… ▸ Claude connector, then call again. Do not work around it.

## Editing in their style

`editing_style` returns, from the settings their edited photos carry:

- `controls`: each control they move, `usedOn` (share of edited photos), `median`, `low`, `high` (quartiles), in the app's own units.
- `perCamera`: the same per camera body; prefer it when the photo's camera is listed.
- `presets`, `profiles`: what they reach for most.
- `masks.kinds`: which selections they use (sky, subject, people, linear…).
- `last90Days.changed`: controls whose typical value moved lately (`before` → `lately`). Recent taste wins over the long-run median.
- `highIso`: whether they denoise high-ISO frames.

How to use it:

- Start from their median for a control they use on more than about a third of photos, then adjust for the photo (exposure and white balance are per photo; contrast, presence, colour grading, sharpening and grain are taste).
- A control they almost never touch stays alone unless the photo needs it; say so when you move it.
- If they use a preset on most photos, apply it first (`apply_preset`) and adjust from there.
- After editing, show `render_preview` and say in a line which of their habits you followed and where you departed.
- The summary is statistics, not rules. A request in the conversation always wins.

The app refreshes the summary once a day while the connector is on and keeps a weekly line of history; it is also on disk at `~/Library/Application Support/LightCraft Classic/classic-style.json` (and `classic-style-history.jsonl`). Numbers and names only: no pixels or file paths.

## Tools

- `ai_mask {kind, values?, id?}`: one-click mask and its adjustments in one call. Kinds: subject, sky, background, people, mountains, architecture, vegetation, water, natural ground, artificial ground, face skin, body skin, teeth, iris and pupil, eye sclera, lips, eyebrows, hair, clothes. Sky and the landscape kinds need the scene pack.
- `lens_blur {amount, id?}`: depth-based with the depth pack installed (`usesDepth` in the reply).
- Bracketed shoots (real estate, interiors), Lightroom Classic's stacking workflow:
  1. `auto_stack {}` puts each exposure bracket in a stack. With no `gap` it is fitted to the shoot; `preview: true` only counts (`{stacks, photos, gap, unstacked}`). Check the count against what the owner expects (rooms × brackets) before stacking.
  2. `list_stacks {}` shows each stack's photos with shutter, aperture, ISO and exposure bias, and the merge results it holds (`merged`).
  3. `merge_hdr_stacks {}` makes one HDR per stack (`<first photo>-HDR.dng` beside the sources) and puts it on top of its stack; stacks that already hold an HDR are skipped unless `again: true`. `deghost: low | medium | high` when people or foliage moved. In the open window it waits for the background merges (`running: true` = still going; call `list_stacks` later).
  The HDRs are new files on disk beside the originals: say so, and say how many, before merging a whole shoot.
- `set_develop {values}` after `list_controls`; `get_develop`; `crop`; `apply_preset`.
- `render_preview {id?, max_side?}` to look; `export` to write files (ask where).
- `intelligent_features {action, pack}`: list or download model packs (objects 323 MB, scene 110 MB, depth 50 MB). Ask the owner before downloading. The scene pack is licensed for non-commercial use.
- `lightroom_import {what}`: `find` lists Lightroom catalogs and Adobe's preset folders; `presets` imports every preset and profile (use `dryRun` first and report the count); `catalog` with `path` imports one catalog. Adobe's files are only read. Importing a catalog is large: confirm with the owner first.
- `command_list {filter}` and `command_run {id, params}` reach every other command (gradients, brush, colour and luminance range masks, culling, keywords, print…). Other masks: `command_run {id: "mask.add", params: {kind: "linear" | "radial" | "luminanceRange" | "colorRange" …}}`.

## Care

- Edits are undoable (`command_run {id: "edit.undo"}`); deleting photos, emptying trash and overwriting exports are not: confirm first.
- Never write to a Lightroom catalog or Adobe's folders.
- Photos of people: do not export or share them anywhere without the owner asking.
