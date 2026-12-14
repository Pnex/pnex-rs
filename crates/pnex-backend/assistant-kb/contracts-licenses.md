---
id: contracts-licenses
title: Contracts and licenses — clauses, end dates, renewals, customer environments
kind: feature
pages:
nodes: action_trigger, document_text, llm_text, object_upsert, ontology_query, ontology_trigger
err_codes: document-text-no-text, ontology-link-cardinality
tools: query_ontology, get_object, create_object, open_link
tags: contract, contrat, framework contract, contrat-cadre, license, licence, clause, renewal, renouvellement, reconduction, notice, préavis, expiration, expired, expirée, end date, date de fin, users, utilisateurs, environment, environnement, SaaS, on-premises, air-gapped, sponsor, payer, payeur, CSM, order, commande
---
The **Contracts and licenses** pack says what each customer signed and what it opens. Install it on **Ontology › Packs**; it installs **Sales follow-up** too. Its application **Contracts and licenses** has four screens: *Renewals*, *Licenses*, *Contracts and clauses*, *Environments*.

## Licenses
A **License** is the right of one customer site to use the product. It has a *Key* (unique), a *State* (planned, active, expired, closed), a *Kind* (paid, trial, free, internal), *Maximum users* or *Unlimited users*, and a *Customer order*. Link it to the company with **is a license of**, to the site with **is used at**, to its contract with **is covered by**, and to its installation with **is hosted on**. People are linked too: **is the user contact of**, **is the paying contact of** (from the person), and **is followed by** (the colleague who follows it). The same person may be both contacts.

A license has two ends. *Access ends on* is the last day the users can sign in. *End in the contract* is the last day agreed. With the flow model **Contracts · ends that differ** deployed, *Ends differ* says when they are not the same day.

## Renewals
With **Contracts · renewals and notices due** deployed, each morning an active license that ends within 60 days makes one task on its account, shown in My day. A license whose access is over becomes expired. A contract whose *Give notice by* comes within 30 days makes a task too. PneX renews nothing and cuts no access. After a renewal, write the new dates and set the state back to active.

## Contracts and clauses
A **Contract** has a *Number*, a *State*, an *End*, a *Renewal* (tacit, express, none), *Give notice by* and a *Signed document*. Link it to the customer with **is a contract with**. A contract signed under a framework contract is linked with **is covered by**.

A **Clause** has a *Kind* (term, renewal, notice, users, price, availability…), *In short* (3 months, unlimited users), the exact *Text*, and the days it applies between. Enter it by hand, or let the model read it: deploy **Contracts · clauses of a document**, upload the signed document to the media library, pick it as *Signed document*, then press **Read the clauses**. Each clause waits on the **To validate** page: accept it, correct it or reject it. A clause whose words are not in the document is dropped. The text of the contract is sent to the AI provider of the organization.

Nothing is proposed? The contract has no *Signed document*, the flow is not deployed, or the document is a scan without text (**document-text-no-text** on the flow node): enter its clauses by hand.

## Load a file
Pipelines has **Licenses (file)**, one row per license. Load the file into its table, then run it. Its description lists the columns. The account, the site and the people are named by their object id, because a short name in a file may match several records. An id that is not found is left out and the license is still written.

## Passwords
Never write a password on a license or an environment: everyone who reads the ontology would see it. Keep it in a vault.
