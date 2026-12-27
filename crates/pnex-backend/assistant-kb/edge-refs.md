---
id: edge-refs
title: Edge referentials
kind: feature
pages: /edges/refs
nodes: 
err_codes: edge-host-taken
tools: 
tags: wifi, ssid, password, server, host, referentials, provisioning, lan, référentiels, mot de passe
---
The Referentials page (Devices menu, titled Edge referentials) stores the Wi-Fi credentials and PNeX server addresses that device registration uses to compile firmware. Device registration needs at least one Wi-Fi credential and one PNeX server.

## What you can do

- Two tabs: **Wi-Fi credentials** and **PNeX servers**.
- **Add Wi-Fi credential**: SSID and password. The password can be typed (stored encrypted) or picked from an existing secret of the Secrets page. The **Secret** column names the secret that holds the password and opens the Secrets page; a row without a password shows "No password".
- **Add PNeX server**: the host the boards will connect to. **Detect PNeX servers on the LAN** scans your local network (optional LAN prefix, empty = auto) and lets you **Register** a server it finds.
- **Edit** or **Delete** an entry from its row.
- The same entries appear as pickers in the Wi-Fi step of the Register wizard on Devices & agents, where you can also add one on the fly.

## Good to know

- A device cannot reach "localhost": enter the server's LAN address (for example 192.168.1.16:5150).
- A deployment can declare a default server: it comes first in the list and in the Register wizard, preselected, marked "Default server of this deployment". It cannot be edited or deleted, but you can still add other servers (another LAN address, another name).
- The server TLS certificate must cover every host you add, otherwise devices built for it never connect.
- Every firmware is unique to its device. Changing a Wi-Fi password rebuilds nothing: devices already flashed keep the old credentials until you rebuild and reflash them one by one.
- Deleting an entry only affects future builds; devices already flashed keep working.
- Secrets only transit the build queue; they never appear in the UI after saving.
- Viewers see the page read-only.
