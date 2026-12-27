---
id: devices
title: Devices & agents
kind: feature
pages: /devices
nodes: device_read, device_write
err_codes: access-denied, build-in-progress, pin-flow-conflict, pin-reserved-by-flow, pin-device-offline, board-reserved-screen, device-board-unknown, device-board-soc-mismatch
tools: 
tags: references, used by, device, devices, agent, board, pinout, pins, firmware, ota, flash, provisioning, token, capteur, carte, appareil
---
The Devices & agents page (Devices menu) is the registry of the organization's boards and edge agents: register them, build and flash their firmware, update them over the air, and configure their pins from an interactive board pinout.

## What you can do

- **Register** opens a 4-step wizard: Identifier (unique device id, 16 characters max, optional labels), Model (Generic PNeX, Predefined boards or Agents), Wi-Fi (credential and PNeX server picked from the Edge referentials), Review. **Create & build** starts the firmware build right away; you can close the window, the build runs on the server.
- The list filters by type (Sensor, Actuator, Mixed), status and capability, filters by label (**Filter by label**, e.g. `site:serre`), and shows the firmware state: Up to date, Update available, Build in progress, Build failed, Offline.
- Row actions: **Flash** (Web Serial in Chrome/Edge, or the desktop app), **Update over the air**, **Rebuild**, **Download**, **Detail**. Select several rows for **Build selected** or **OTA selected**.
- **Detail** shows capabilities, the provisioning token and encryption key (Reveal / Copy, never share them), the **Labels** card (type `name:value` or `name`, Enter, then **Save**), and the board pinout. Click a pin to set its Mode (digital in/out, PWM, analog), Safe state and **Read interval**, or to write HIGH/LOW or a PWM duty by hand.
- The **References** tab of the detail lists what the device **Uses** (catalog model, board, custom firmware) and what it is **Used by**: deployed flows, dashboards, rules, annotation layers, sites of the map, streams it captures, and objects whose series its sensors feed. Click a line to open it. A kind you may not read, or an object you may not see, is left out. Check it before you delete or rename a device: flows and dashboards name a device by its identifier.
- **Change board** (next to the board name in the detail, write roles): when the device was registered on the wrong variant — for example a NodeMCU with a soldered OLED registered as a plain NodeMCU, whose screen then stays black — pick the board actually wired among the boards with the same chip. Pin settings are kept and a soldered screen follows the board; rebuild the firmware, then update the device. No need to delete and register it again.
- An agent (Linux or Windows computer) shows an install card with a single-use enrollment code and its discovered keys.

## Good to know

- A board publishes nothing until at least one input pin has a read interval: an amber banner warns when the device is connected but no pin is subscribed.
- Changing the mode of a pin used by deployed flows asks to **Stop flows and apply**.
- An output pin driven by a deployed flow is greyed out: it cannot be written by hand (one writer per output pin).
- An offline device is read-only; an OTA update to an offline device is queued until its next connection.
- Building does not update a device: deploy over the air (or flash) afterwards. Each build gets a new build number; deploying the version the device already runs is forced automatically ("Same version").
- The Android app cannot flash over USB: flash from a computer, then update over the air.
- **Labels** are a plain search aid shared by the whole organization: chips `name` or `name:value` (lowercase letters, digits, `_`, `-`), on every object you can list (devices, media, dashboards, flows, 3D tours, sites and their folders, pages, cases and objects, functions, custom firmware, controls, streams, vision models, notification channels and templates, annotation layers). A label belongs to the object that carries it: it is never inherited from a folder. Filter any list with **Filter by label**: press Enter to add each label as a chip, several labels show only the objects carrying all of them (× or Backspace removes one). Or type `#value` (or `#name:value`) in the search box of the sidebar.
- Viewers see the page read-only.
