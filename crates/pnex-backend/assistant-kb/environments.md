---
id: environments
title: Agent environments (the image an agent runs in)
kind: feature
pages: /agent-tooling
nodes: 
err_codes: environment-not-found, environment-version-not-found, environment-name-taken, environment-version-conflict, environment-secret-in-dockerfile, image-registry-in-use, environment-build-not-found, environment-build-unavailable, environment-build-no-write-secret, environment-build-running, environment-scan-not-found, environment-sbom-unavailable, environment-build-not-ready, environment-build-logs-unavailable, environment-scan-refused
tools: 
tags: environment, dockerfile, image, version, build, agent, context
---
An environment describes the image an agent runs in. Its source lives in PneX: a Dockerfile, its text context files and its build arguments, with no git repository involved. It also names the image registry its images go to.

They are listed in the Tooling page (AI menu), Environments tab, with their active image and their isolation. **New environment** asks for a name, a description and the image registry; the new environment opens on its editor. A click on a row opens a drawer on the right: where the source, the latest build and the active build stand, the agents that run in it, its settings, **Activate build vN** when a newer image waits, and **Open the editor**.

## The editor
- The editor is full screen. A strip above the code says where things stand: the source version (or the unsaved draft), the latest build and its state, and the active build that runs execute. "No active build" means runs of this environment cannot start.
- The files are listed on the left: the Dockerfile, then the context files. Type a path under the list and press Enter or **+** to add one; **Rename** and **Remove the file** act on the open file. A changed file shows a diamond. The code is coloured by the name of the file.
- **Build arguments**, above the code, are name and value pairs passed with `--build-arg`; they are saved with the version.
- One button is filled at the top: **Save vN** while there are unsaved changes, else **Build vN** for the version shown (it takes `environments:build`). **History** lists the versions: **Open** loads one into the editor, **Compare** shows its differences with the latest one, **Restore** saves it again as a new version.
- **Builds** opens the list of builds in the right drawer, newest first; it reloads by itself while an image is built or scanned. **Log** on a build shows its log at the bottom of the editor, where the log of a build just started opens by itself. **Settings** changes the name, the description, the image registry and the isolation.

## Versions
- Each save creates a new numbered version, which never changes afterwards. Its fingerprint is the SHA-256 of its source.
- A save names the latest version it was based on. If someone saved in between, it is refused rather than overwriting their work.
- The source is limited to 1 MB in all, text only. A binary comes from the base image, or from a download pinned by checksum in a `RUN` step.

## Builds
An Admin starts the build of a version. It runs in a pod created by a runner of the organization, whose cluster must allow it. The image goes to the registry of the environment, and the build records its digest: a run executes that digest, never a tag. One build runs at a time per environment. A build nobody takes within an hour fails.

Builds reuse what earlier builds of the same environment produced, when the deployment has a cache store: a second build of an unchanged Dockerfile is much shorter. Each environment has its own cache, and a build can reach no other.

## Activating
An Admin chooses the active build with **Activate** on a build: the image the runs of this environment execute. Going back means activating an earlier build. Only a build that produced an image can be activated. With the scan policy set to refuse, a build over the threshold cannot be activated.

## Scans
When the deployment has a scanner, each successful build is scanned for known vulnerabilities. The build shows its critical, high and fixable counts; clicking them opens its flaws, each with the version that fixes it when one exists, and how many count against the threshold of the organization. A rebuild often picks up that fix through a newer base image. The active build is scanned again every day, since a flaw is often published after the build. A failed scan leaves the build usable. The scan sees the image only: not what a setup step installs later, nor the code of the project.

## SBOM and ontology
Each scan produces an SBOM, the list of what the image contains, in the CycloneDX format. The document can be downloaded from the build, and the follow-up of an environment lists each of its scans with its counts per severity. The scan also fills the ontology, with the Software supply pack installed on first use: the image, its SBOM, its components and the vulnerabilities it is exposed to. A component is shared by every image that holds it, so a query can answer where a package runs. A vulnerability a later scan no longer finds closes its link, which stays in the history.

## Limits
- Reading takes `environments:read`. Saving takes `environments:write`, held by Members. Deleting takes `environments:delete`, held by Admins.
- A registry used by an environment cannot be deleted.

## Troubleshooting
- **"This deployment has no builder image"**: the platform administrator has not configured builds.
- **"The registry has no write secret"**: in the Image registries tab, edit the registry of this environment and add its write secret.
- **"A build is not finished"**: wait for it to end, then start the next one.
- **"This source holds what looks like a credential"**: the message names the file or build argument. Remove the value. A build argument stays readable in the image history, so it is no place for a secret either.
- **"This environment changed since you opened it"**: reload it, then save your changes again.
- **"Registry used by an environment"**: point that environment to another registry, or delete it, then delete the registry.

## The journal of a build
- When a build ends, its runner sends the last lines of the build, secrets masked. Read them on the build to see why it failed.
- **A failed build without a log** often stopped before it started. In the Image registries tab, check that the registry of this environment shows its write secret as set, type it again if not, then start a new build.
- `environment-build-logs-unavailable`: the journal cannot be read on this deployment right now; the build itself is not affected.

## The scan policy
- Each image is scanned for known flaws. By default, a critical flaw that a newer package fixes is only signaled: a notice says the image should be rebuilt.
- The threshold and its effect are the two lists above the environments. An admin can lower the threshold to high flaws, or turn it off, and can choose to refuse: then an image over the threshold can neither be activated nor run (`environment-scan-refused`) until it is rebuilt.
- A change of the policy applies at once to the next activation and the next run.

## Isolation
- Each environment says where its runs execute: in a pod (the default) or in a micro-VM of their own, a stronger wall between the agent and the cluster.
- Only an admin changes it, in the Settings tab of the environment's editor; the list shows it. It applies to the runs started after the change.
- A run that declares services (a test database, a cache) still runs in a pod, even in a micro-VM environment.
- A micro-VM run waits in the queue until a micro-VM runner is free: if it never starts, check in the Runners tab that one is online.
