---
id: kits
title: Kits of the hub
kind: feature
pages: /kits, /admin/status
nodes:
err_codes: kit-hub-off, kit-hub-unreachable, kit-none, kit-changed, kit-pnex, kit-pack, kit-bind
tools:
tags: kit, kits, describe your task, décrivez votre tâche, hub, hub of kits, hub des kits, install a kit, installer un kit, slot, param, catalogue, catalog, sovereign, souverain, air-gap, internal repository, dépôt interne, git
---
A kit is a folder of YAML manifests that another organization can install: flows, rules, channels, dashboards and the like, with the objects it needs from you named as slots. The hub of kits is a Git repository. **Knowledge › Kits** lists the kits of the hub and the kits this organization installed.

## Install a kit
1. Open **Knowledge › Kits** and click a kit. The page shows its README, the objects it writes and what it needs: packs, secrets, connectors. Click an object to read its whole YAML manifest before you install.
2. Under **Install**, choose an object of this organization for each slot, and change a param if its default does not fit.
3. Click **Install the kit**. The objects are written with your rights: you need the Member role, and each object needs the permission it always needs.

The install is kept under **Installed in this organization**, with the version, the commit of the hub, who installed it and the objects written. An agent, a flow or an access key cannot install a kit: only a person can.

## Update an installed kit
Open the kit again in **Knowledge › Kits**. When the organization already holds an install of it, the page shows **Update from version …**: each object of the kit with **To create**, **To update**, **Unchanged** or **No longer in the kit, kept**. The form starts from the slots and params of the install.
- **Changed in the organization since the install**: someone edited this object after the install. The update writes over that change: read the lines before you go on.
- An object that the new version no longer has stays in the organization. An update deletes nothing.
- A slot that the new version adds has no binding yet: choose an object for it, then the changes show.
Click **Update the kit**. The update is kept as a new install.

## Choose the hub, or none (platform admin)
**System › Platform status**, card **Hub of kits**:
- **Use the public hub** fills the address of the public repository.
- An internal repository: give its HTTPS address and, for a private one, an access token. The token stays in the platform vault and is never shown again.
- **Turn the hub off**: the Kits page shows no catalogue and PNeX never reaches the hub. Everything else works as usual. The installs already made stay listed.

Without a setting, the deployment gives the hub (`PNEX_HUB_URL`; empty turns it off).

## Good to know
- **The hub is off** (`kit-hub-off`): a platform admin turned it off, or the deployment did. Ask them to set a hub on the Platform status page.
- **The hub does not answer** (`kit-hub-unreachable`): the repository is down, the address is wrong, the token is refused, or the network of the server does not reach it. PNeX waits 10 seconds at most, then the rest of the app goes on. Try again later, or ask a platform admin to check the address and the token.
- **The hub changed** (`kit-changed`): someone pushed to the hub since you opened the kit. Open it again, then install.
- **This kit installs on PNeX … only** (`kit-pnex`): the kit asks for another version of PNeX than this server.
- **Install the pack … first** (`kit-pack`): open **Knowledge › Ontology › Packs** and install the pack at the version shown.
- **The kit does not install with these choices** (`kit-bind`): a slot is empty, a param has the wrong form, or an object of the kit is refused. The message says which.
- **No such kit** (`kit-none`): the kit left the hub. Refresh the page.
- A missing secret does not stop the install, but the object that uses it fails until you add it on the **Secrets** page.
