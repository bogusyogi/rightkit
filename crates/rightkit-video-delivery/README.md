# rightkit-video-delivery

A content brief to a delivery envelope. `handle_method` serves `brief.check` and `brief.run`: one
render per platform group, QA on each, SRT captions, a thumbnail, a `delivery-envelope` for every
render that passed and that the brief's review mode allows, and an export manifest for every render. The app supplies its engine handlers
through `DeliveryHost`, and its platforms, engine identity and wording through `DeliveryConfig`.
