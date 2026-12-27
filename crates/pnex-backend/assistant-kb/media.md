---
id: media
title: Media library
kind: feature
pages: /media, /media/:id
nodes: 
err_codes: access-denied, media-last-version, media-file-too-large, media-format-unsupported, media-analysis-no-asr, media-analysis-busy, media-analysis-capture-failed, media-analysis-transcribe-failed, media-diff-unsupported
tools: 
tags: media, médias, transcription, transcribe, speakers, locuteurs, audio, library, bibliothèque, video, vidéo, mp4, photo, panorama, 360, splat, floor plan, plan, upload, version, take 360, onnx, glb, 3d model, modèle 3d
---
The Media library (Media › Library) stores the organization's versioned files: photos, 360° panoramas, 3D splats, floor plans, videos (MP4, MOV, WebM), 3D models (GLB, shown in a 3D viewer with their animations and skeleton) and vision model files. They are reused by object galleries (Ontology › object › Gallery), 3D tours (Studio), annotations, map POIs, the Vision Lab (frames of a video) and object detection models.

## What you can do
- **Upload** a file: choose a **Name** and a **Type** (auto-detected when "auto": a 360 panorama is recognised automatically).
- Filter by type (**All**, **Photo**, **360° Panorama**, **3D Splat**, **Floor plan**, **Vision model**), or filter by label. The search box finds a name, and also a passage in the text of the indexed documents (listed under **In the text of the documents**). Each row says where the file comes from and how its analyses stand.
- Click a row: the media opens in the right drawer with the tabs **Preview** (as is: interactive 360 viewer for panoramas, 3D splat viewer; annotations are not shown here, see the Annotations page), **Analyses**, **Versions** (**Add a version**; **Open**, **Compare** or **Restore** an older one) and **Details** (format, origin, labels, place, **Delete the media**). The bottom of the drawer has **Open the page**, **Download** and **Add to a case**.
- **Open the page** gives the whole screen to the media; its **Analyses**, **Versions** and **Details** buttons open the same panels. Click the name there to rename the media.
- **Transcribe** an audio or video file from its **Analyses** tab: the speech is transcribed with its speakers (S1, S2…, never named automatically), as fast as the transcription engine allows, on the time of the file. It uses the first valid transcription profile of the organization (Streams › Models and profiles); without one the step is greyed with **Set up**. One file transcription runs at a time per organization (*media-analysis-busy*).
- In the installed apps (not the browser): **Take a photo**; on Android also **Take 360** to capture a panorama with the phone, stitched on the device for a quick preview; the server then builds an HD version that replaces the preview automatically.

## Comparing versions
- On a document with several versions, **Versions** › **Compare** shows the paragraphs added, removed and changed between two versions (*media-diff-unsupported* when the file's text cannot be read).

## Good to know
- Versions are kept: adding a version never overwrites the previous one. The last remaining version cannot be deleted alone; delete the whole asset instead.
- Files above the server's size limit are refused ("File is too large").
- Deleting a media used by a tour, an annotation layer or a POI leaves a "(deleted)" or "(missing target)" reference there.
- Previews of some formats are only available in the web interface.
- A transcription that ends in *media-analysis-capture-failed* found no audio to read. A video without sound (many surveillance cameras) has nothing to transcribe: start only the detection. Otherwise the audio track is unsupported or damaged: upload the file again in another format. *media-analysis-transcribe-failed* means no part could be transcribed: check the profile's models in Streams › Models and profiles, then relaunch.
- **Labels** are a plain search aid shared by the whole organization: chips `name` or `name:value` (lowercase letters, digits, `_`, `-`), on every object you can list (devices, media, dashboards, flows, 3D tours, sites and their folders, pages, cases and objects, functions, custom firmware, controls, streams, vision models, notification channels and templates, annotation layers). A label belongs to the object that carries it: it is never inherited from a folder. Filter any list with **Filter by label**: press Enter to add each label as a chip, several labels show only the objects carrying all of them (× or Backspace removes one). Or type `#value` (or `#name:value`) in the search box of the sidebar. Edit them in the **Details** tab of a media.
- Only Owners, Admins and Members can upload, version and delete.
- Only known formats are accepted, and the file's extension must match its content: images (JPEG, PNG, WebP, GIF, AVIF, HEIC), videos (MP4, MOV, WebM), sounds (WAV, MP3, OGG, FLAC, M4A, WebM), splats (.ply, .splat, .ksplat, .spz), models (.onnx, GGML/GGUF, sherpa-onnx .tar/.tar.gz/.tar.bz2/.zip archives) and documents or tables (PDF, Word, text, Markdown, CSV, Excel, ODS). Anything else, a renamed file or a format that does not fit the chosen kind is refused (*media-format-unsupported*).
