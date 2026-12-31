---
id: stations
title: Stations (a graphic app in a pod, its screen for its owner)
kind: feature
pages: /stations, /stations/:id
err_codes: station-not-found
tags: station, VNC, Firefox, WhatsApp Web, app without API, pod, relay token, screen, owner
---
A station is a permanent pod that runs a graphic application without an API, for example Firefox with the PneX extension. Its owner opens its screen in PneX and uses it like their own computer. The pod opens no port: a small relay in the pod connects out to PneX and carries the screen.

They are listed in the **Stations** page (menu Sources), with their state (online, offline, never linked), their owner and their flavor.

## Creating one
- A Member clicks **New station** and gives it a name. The caller is its owner: only the owner ever sees its screen. An Admin can delete a station, never see it.
- PneX shows the relay token once. It also shows the commands an admin runs in Kubernetes: a Secret with the token, then the chart `deploy/station/chart`.
- The station shows as online once its relay connects.

## Opening the screen
- Click the station. Its owner sees the screen when it is online. PneX keeps no image, key or clipboard of it; the audit trail notes when a view starts and ends.
- Symptom: « Only the owner of the station sees its screen ». Cause: another member opened it. Fix: nothing, this is by design; the owner opens it.
- Symptom: « The station is offline ». Cause: its relay is not connected (pod stopped, wrong token, network policy). Fix: ask the admin who installed it to check the pod; a deleted station needs a new one.
- Symptom: « The view closed ». Cause: the network or the station cut the view. Fix: click **Reconnect**.

## Deleting one
- **Delete the station** revokes its token: the relay is cut. The pod and its profile stay until an admin uninstalls the chart.

The assistant cannot open, create or delete a station, and never sees its screen.
