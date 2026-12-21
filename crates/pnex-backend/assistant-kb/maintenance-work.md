---
id: maintenance-work
title: Maintenance work — customers, sites, equipment history, work orders, stock and suppliers
kind: feature
pages:
nodes:
err_codes: ontology-link-not-allowed, ontology-transition-refused, ontology-transition-performer
tools: query_ontology, aggregate_objects, get_object, create_object, open_link, close_link
tags: maintenance, GMAO, CMMS, intervention, dépannage, repair, work order, ordre de travail, OT, customer, client, site, chantier, operates, exploite, equipment history, historique, antécédents, stock, en stock, on hand, warehouse, magasin, vehicle, véhicule, stock location, emplacement, supplier, fournisseur, price, prix, lead time, délai, replacement, remplacement, prepare, préparer, technician, technicien
---
The **Augmented maintenance** and **Maintenance partners** packs hold the field work of any trade. They say who the customer is, where its equipment stands and what was done on it. They also say which parts are in stock and who sells them. Nothing in them belongs to one trade.

## Who is the customer
A customer is an **organization** (a company) or a **person** (a private customer) linked to a **site** by **operates**. A company that maintains its own sites is the customer of its own sites. Equipment (machine, pump, controller, compressor…) is placed in its site. To answer "what do we have at this customer", read the customer's sites through **operates**, then the equipment of each site.

## The history of an equipment
Every work order on an equipment is linked to it by **concerns** (`work_order_on`). Read the work orders of the equipment, newest **Requested on** first. Give the kind, the state, the **Report** and the **Labor (hours)**. Add the parts each one used (**uses part**, with the quantity). Field notes linked by **is a note on** add what technicians wrote on the spot. Give dates and facts as stored; never guess a cause the records do not hold.

## Stock and suppliers
Stock is kept per **stock location** (warehouse, on site, vehicle). A **stock level** has one line per part and location: **On hand**, **Reorder point**, **Below reorder point**. The flow **Maintenance · stock levels** writes its numbers. It stays a draft until someone deploys it. When no stock level exists, say so instead of answering zero. A supplier is an organization linked to the part by **supplies**. The link holds **Unit price**, **Lead time (days)**, **Minimum order**, **Price as of** and **Preferred**. Say the price date with the price.

## The steps of a work order
The state of a work order is a process, shown in **Automation › Processes** (/processes).
- An order is created requested, planned or in progress. Work recorded once it is over is created **Done**, with its **Report** and **Done on**.
- Requested to planned: an agent, or a person in its place, with a **Due on**. The organization chooses who decides what the agent plans; by default a person accepts it in **To validate** (/proposals).
- Starting, putting on hold, resuming, finishing and cancelling: a person. Finishing asks for the **Report** and **Done on**.
- Reopening a done order: an admin. An order in progress is put on hold before it is cancelled. A cancelled order does not come back: create a new one.
- Late: 48 hours in requested, 7 days on hold. An owner or admin changes these delays on the process page.

## Preparing a part replacement
1. Find the equipment and the part (the parts list of its model, or a reference: see the spare parts card).
2. Create a **work order**: kind corrective, state requested, **Requested on** today and a description of the fault. Set **Parts taken from** to the stock location the technician will use.
3. Link the work order to the equipment with **concerns**, and to each part with **uses part** and its quantity.
4. Tell the user what was created and what is in stock at that location.

Preparing never takes parts out of stock: the flow **Maintenance · parts issued on closure** does it when the work order is **Done**.

## Following up
Open work orders are those requested, planned, in progress or on hold. Filter by **Due on** for what is late, by **is assigned to** for a technician's list, by the customer's sites for one customer.

## Troubleshooting
- **A change of state is refused** (`ontology-transition-refused`): the steps above do not allow it, from planned to done for example. Set the order in progress first.
- **An assistant, a flow or an agent may not change the state** (`ontology-transition-performer`): a person makes this step on the page of the work order. Only planning is open to an agent.
- **Parts added to a reopened order stay in stock**: its parts were already issued once. Add a stock movement by hand.
- **A link is refused** (`ontology-link-not-allowed`): the link type does not join these two kinds of object. **operates** goes from an organization or a person to a site only. Check the link types on the ontology page.
- **Stock is empty although parts were received**: the stock movements exist but the flow **Maintenance · stock levels** is not deployed. Deploy it from the flows page.
