---
id: outposts
title: Outposts (reading a private source, by named reads only)
kind: feature
pages: /outposts, /outposts/:id
nodes: outpost_read
err_codes: outpost-not-found, outpost-offline, outpost-read-unknown, outpost-read-params, outpost-approval-required, outpost-environment-taken, outpost-environment-mismatch, outpost-code-invalid, outpost-csr-invalid, outpost-unauthorized, outpost-series-no-table, outpost-series-limit
tools: list_outpost_reads, ask_outpost_read, case_outpost_reads
tags: outpost, private source, enrolment code, policy, PostgreSQL, S3, Redis, Kubernetes, Docker, VM, named read, audit, revoke
---
An outpost is a small program an organization installs next to a private source: in Kubernetes, with Docker, or on a VM. It calls PneX and opens no port. It plays only the reads written in its own policy, a YAML file that stays with the organization: PneX names a read and gives its values, never the text of the request.

They are listed in the **Outposts** page (menu Sources), one per environment, with their state, when they were last seen, their version and how long their rows are kept.

## Installing one
- An Admin clicks **Declare an outpost**, gives the environment (the same name as in the policy) and how long rows are kept, 24 hours by default and 720 at most.
- PneX shows an enrolment code once. It works once, for one hour. The same window gives the first lines of the policy, the certificate of the server to save as `server-ca.pem`, and where to put the code for each way to install: Kubernetes, systemd, Docker.
- The outpost makes its own key, gets its certificate, then renews it alone. Delete the code afterwards.

## Managing one
- Click an outpost to open it. **Change the settings** sets how long rows are kept (a shorter time also erases older rows) and **Let the AI read the rows**, off by default.
- **New enrolment code** reinstalls it: using the new code cuts the installation in place.
- **Revoke** cuts it at once. The journal of its reads stays.

## Asking for a read
- In a case, the timeline bar has **Ask for a read** (for who holds `outposts:run`): choose the environment, then one of the reads its outpost announces, and fill in its values. The answer opens as soon as it comes, and stays on the *Reads* line of the timeline at its date; a click opens it again.
- The *Links* view of the case shows what its reads looked at, under their environment: the target (a database, a bucket, a cluster…), and for a cluster its namespace, deployments and pods. Click a node to open the latest read that saw it. Several reads complete the same tree. An object that no longer exists stays there: the view does not say it is gone.
- Symptom: a read succeeded and the *Links* view shows nothing of it. Cause: the outpost, or PneX, is older than this feature. Fix: update both, then ask for the read again.
- The rows themselves never go to the *Links* view alone. In the opened read, tick the rows that matter and press **Retain**: they make one event at their own date, whose note cites the read and keeps the rows. Its title can then be corrected.
- What is retained stays in the case after the rows of the read are erased, and the assistant can read it there, even when **Let the AI read the rows** is off.
- An outpost announces the name, version and parameters of the reads its policy allows, never the text of the request, the addresses nor the accounts. After a change of its policy, restart it.
- A read may tell what a file kept at the client really is (`type`, from its first bytes, whatever its name says: PDF, text, picture, video) and, for a media, its container, codec, dimensions and duration, or `readable: false` when its header is broken. An empty `readable` means not known, never broken. A file cut after its header, as an upload that stopped, still says `readable: true`. `encryption` is `declared` when the format says so, `suspected` when the bytes look random and no type is known: say then that the file is probably encrypted, not broken. The file itself never leaves. No row means that the file is absent.
- **No outpost announces a read**: none is installed yet, or its version is older than this function. 
- **A read wants an approval**: give a reason and ask. The request waits in **To validate**, where *another* person with `outposts:run` accepts or rejects it within 24 hours; nobody accepts their own request. Once accepted, the read leaves unchanged and its answer sits on the timeline.

- An Admin may name the OpenObserve stream where the client's log collector sends the outpost's own journal (journal_stream, set through the API). Each hour PneX compares it with its own. A read that shows in one journal only warns the Admins in the bell: check the collector first, then who played the read.
- In **Sources › Outposts**, the page of an outpost has an **Approvals** section. An Admin adds a rule there (**Add a rule**) for one read or for **Every other read**. A rule may make a read wait even when the policy of the outpost lets it go alone, and may name who is told, several approvals in order, a reminder and someone who takes over. Such a rule never lifts an approval the policy wants. Who is told sees it in the bell. The first approval may be a validator agent: it accepts or rejects the request, and a person decides when its answer is unclear. The read always leaves in the name of who asked. The screen does not offer a validator agent yet: it is set through the API.
- **This read waits for an approval**: it was asked directly while a rule wants an approval. Give a reason and ask again.

## What the assistant and the agents can do
- The assistant lists the announced reads (list_outpost_reads), asks for one in a case (ask_outpost_read) and lists the reads of a case (case_outpost_reads), with the rights of the person: asking needs `outposts:run`. An internal agent needs the same permission on its own account.
- The read is the same as one asked by a person: same policy, same journal, same place on the timeline. A read that wants an approval still waits for another person. When the assistant or an agent is not sure of a read or of its values, it files the read with its doubt as the reason, and a person decides.
- The assistant sees the rows only when an Admin checked **Let the AI read the rows** on that outpost AND the outpost policy opens that read: `rows: open` on its line, or, without that field, a read of a state (Kubernetes lists but events, storage, files, network, Redis). SQL, logs, events, HTTP and commands stay closed unless their line says `rows: open`. The outpost page lists the open reads. Otherwise it sees the state and the number of rows, and the person opens the answer in the case.

## Asking from a flow
- The **Outpost read** node asks for one announced read for each message. Choose the outpost and the read, fill in the values, then give the key of the case, for example `$msg.payload.id` for a ticket. The same key always finds the same case; a new key opens one with the given title.
- The answer is in the message: `msg.payload` holds the rows, `msg.read` the state, the number of rows and the case (`case_id`). `succeeded` with 0 rows means the outpost found nothing. `not_read` means nothing is known, and `msg.error` says why.
- The flow gets the rows only when an Admin checked **Let the AI read the rows** on that outpost AND the policy opens that read (same rule); the node settings warn when it does not. Otherwise it gets the state, the number of rows and the case.
- A read that wants an approval is filed once in **To validate** and the flow goes on (`waiting_for_approval`). The next message with the same key and values, within 24 hours of the decision, gets the accepted answer or the refusal.
- **Deploy refused, no outpost announces the read**: the policy changed or the outpost was not restarted since. Restart it, then choose the read again in the node.
- Whoever deploys the flow needs `outposts:run`. The node stops reading when that person loses it: someone who holds it deploys the flow again.

## Its reads
- The page of an outpost lists every read: who asked, when, for which case, and how it ended. A click shows the values and the rows, while they are kept.
- **Refused**: the policy does not allow this read, or its hourly limit is reached. **Expired**: no outpost took it within five minutes. **Lost**: the outpost took it and never answered.

## Following a stream
- Its policy may also follow a Kafka topic, a NATS JetStream stream, a RabbitMQ stream or queue, the topics of a MQTT broker, an Amazon Kinesis stream, a SQS queue, a Google Pub/Sub subscription, a queue of Azure Service Bus or ActiveMQ, an Azure Event Hubs, or an Apache Pulsar topic of the organization: sign-ins, network logs, any JSON events. The outpost adds them up where they are, by entity (an account, a machine) and by time step, and sends only the finished counts. No event leaves.
- With a queue (RabbitMQ, SQS, Service Bus, ActiveMQ) or a Pub/Sub subscription (`queue: true` in the policy), the outpost empties what it reads: it must be made for it, never the queue of an application. The outpost refuses a RabbitMQ queue that another program already reads, a SQS FIFO queue, a Pub/Sub subscription with ordering, and a partitioned Service Bus queue. After a restart it waits for SQS, Pub/Sub or Service Bus to give back the events of the open steps: at least two steps and a few seconds, or `lock_secs` for Service Bus, which must be the lock duration of its queue. No step ends while it reads a backlog.
- With MQTT, each message must be a JSON object with its date. The broker keeps no history: after a cut or a restart of the outpost, the steps it touched are missing. A step that is there is complete.
- The page of the outpost lists them under **Subscriptions**. Someone with `outposts:manage` and `datasets:write` chooses the **Table** that receives each one. Until then the outpost waits; the source keeps the events as long as its own settings say.
- The Table has one row per entity and step: `at` (start of the step), `series`, the names, the measures. The metrics receive the same values under `<subscription>_<measure>`, where `series` replaces the names: look it up in the Table to know who it is.
- An organization follows 10,000 series at most (entities × measures, over its subscriptions with a Table).
- When the policy says `detections: true` under a subscription, the detection rules of the organization can also run on its events, at the client: tick **Run the detection rules on these events** and choose the Table of the findings.
- **The columns are not those of the Table**: the policy changed. Choose a new Table, or put the columns back.

## When it does not work
- **Never connected**: the code is older than one hour or already used, the environment differs from the one of the policy, or the program cannot reach the address of the server. Create a new enrolment code.
- **Offline**: PneX has not heard from it for two minutes. Look at the program where it is installed.
- **An outpost already holds this environment**: open it and create a new code, or revoke it first.

## Limits
- You can list the outposts, but you cannot declare, change or revoke one: that stays with the people who hold `outposts:manage` and `outposts:delete`. You never write the text of a request.
