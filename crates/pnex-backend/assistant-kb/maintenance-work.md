---
id: maintenance-work
title: Maintenance work — customers, sites, equipment history, work orders, stock and suppliers
kind: feature
pages:
nodes:
err_codes: ontology-link-not-allowed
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

## Preparing a part replacement
1. Find the equipment and the part (the parts list of its model, or a reference: see the spare parts card).
2. Create a **work order**: kind corrective, state requested, **Requested on** today and a description of the fault. Set **Parts taken from** to the stock location the technician will use.
3. Link the work order to the equipment with **concerns**, and to each part with **uses part** and its quantity.
4. Tell the user what was created and what is in stock at that location.

Preparing never takes parts out of stock: the flow **Maintenance · parts issued on closure** does it when the work order is **Done**.

## Following up
Open work orders are those requested, planned, in progress or on hold. Filter by **Due on** for what is late, by **is assigned to** for a technician's list, by the customer's sites for one customer.

## Troubleshooting
- **A link is refused** (`ontology-link-not-allowed`): the link type does not join these two kinds of object. **operates** goes from an organization or a person to a site only. Check the link types on the ontology page.
- **Stock is empty although parts were received**: the stock movements exist but the flow **Maintenance · stock levels** is not deployed. Deploy it from the flows page.
