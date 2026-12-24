use serde_json::{json, Map, Value};

use super::*;

const CONNECTIONS_URL: &str = "https://people.googleapis.com/v1/people/me/connections";
const CREATE_CONTACT_URL: &str = "https://people.googleapis.com/v1/people:createContact";
const CONTACT_FIELDS: &str = "names,emailAddresses,phoneNumbers,organizations,photos";

/// A full personal contact, enough to export to vCard and to dedupe/merge.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ContactFull {
    pub resource_name: String,
    pub etag: String,
    pub display_name: String,
    pub given_name: String,
    pub family_name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub org: String,
    /// URL of the contact's primary photo, or empty string if not available.
    pub photo_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullName {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    given_name: String,
    #[serde(default)]
    family_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneNumber {
    #[serde(default)]
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullPerson {
    #[serde(default, rename = "resourceName")]
    resource_name: String,
    #[serde(default)]
    etag: String,
    #[serde(default)]
    names: Vec<FullName>,
    #[serde(default)]
    email_addresses: Vec<EmailAddress>,
    #[serde(default)]
    phone_numbers: Vec<PhoneNumber>,
    #[serde(default)]
    organizations: Vec<Organization>,
    #[serde(default)]
    photos: Vec<Photo>,
}

impl From<FullPerson> for ContactFull {
    fn from(p: FullPerson) -> Self {
        let name = p.names.first();
        ContactFull {
            resource_name: p.resource_name,
            etag: p.etag,
            display_name: name.map(|n| n.display_name.clone()).unwrap_or_default(),
            given_name: name.map(|n| n.given_name.clone()).unwrap_or_default(),
            family_name: name.map(|n| n.family_name.clone()).unwrap_or_default(),
            emails: p
                .email_addresses
                .into_iter()
                .map(|e| e.value)
                .filter(|v| !v.is_empty())
                .collect(),
            phones: p
                .phone_numbers
                .into_iter()
                .map(|p| p.value)
                .filter(|v| !v.is_empty())
                .collect(),
            org: p
                .organizations
                .into_iter()
                .next()
                .map(|o| if o.name.is_empty() { o.title } else { o.name })
                .unwrap_or_default(),
            photo_url: p
                .photos
                .into_iter()
                .next()
                .map(|ph| ph.url)
                .unwrap_or_default(),
        }
    }
}

/// Every personal contact (paged `connections.list`). Read-only.
pub async fn list_all_contacts(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<Vec<ContactFull>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Resp {
        #[serde(default)]
        connections: Vec<FullPerson>,
        #[serde(default)]
        next_page_token: Option<String>,
    }
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let mut out: Vec<ContactFull> = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut params = vec![
            ("personFields", CONTACT_FIELDS.to_string()),
            ("pageSize", "1000".to_string()),
        ];
        if let Some(t) = &page_token {
            params.push(("pageToken", t.clone()));
        }
        let resp: Resp = g
            .get_json(CONNECTIONS_URL, &params)
            .await
            .map_err(String::from)?;
        out.extend(resp.connections.into_iter().map(ContactFull::from));
        match resp.next_page_token {
            Some(t) if !t.is_empty() => page_token = Some(t),
            _ => break,
        }
    }
    Ok(out)
}

fn person_body(name: &str, emails: &[String], phones: &[String]) -> serde_json::Value {
    serde_json::json!({
        "names": [{ "unstructuredName": name }],
        "emailAddresses": emails.iter().map(|e| serde_json::json!({ "value": e })).collect::<Vec<_>>(),
        "phoneNumbers": phones.iter().map(|p| serde_json::json!({ "value": p })).collect::<Vec<_>>(),
    })
}

/// Create a personal contact. Needs the writable `contacts` scope.
pub async fn create_contact(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    name: &str,
    emails: &[String],
    phones: &[String],
) -> Result<(), String> {
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let _: serde_json::Value = g
        .post_json(CREATE_CONTACT_URL, &person_body(name, emails, phones))
        .await
        .map_err(String::from)?;
    Ok(())
}

/// What Google sets itself, in any entry of a person.
const SET_BY_GOOGLE: [&str; 5] = [
    "metadata",
    "canonicalForm",
    "formattedType",
    "formattedProtocol",
    "formattedOwnership",
];

/// `entry` as it may be written back: without what Google sets itself, but still marked as the
/// default one of its kind.
fn writable(entry: &Value) -> Value {
    let mut entry = entry.clone();
    let is_default = entry["metadata"]["sourcePrimary"] == true;
    if let Some(fields) = entry.as_object_mut() {
        fields.retain(|name, _| !SET_BY_GOOGLE.contains(&name.as_str()));
        if is_default {
            fields.insert("metadata".into(), json!({ "sourcePrimary": true }));
        }
    }
    entry
}

fn entries<'a>(person: &'a Value, field: &str) -> &'a [Value] {
    person[field].as_array().map_or(&[], Vec::as_slice)
}

fn value_of(entry: &Value) -> &str {
    entry["value"].as_str().unwrap_or_default().trim()
}

/// Google shows what the contact's own profile says beside what the user saved. Only the latter
/// can be written.
fn is_saved(entry: &Value) -> bool {
    let source = &entry["metadata"]["source"]["type"];
    source.is_null() || source == "CONTACT"
}

/// How many numbers, or addresses, of one contact `connections.list` answers with at most, so how
/// many the form can have shown.
const LISTED_ENTRIES: usize = 100;

/// Said when the contact Google has is no longer the one the form was filled from.
const CHANGED_SINCE_LOADED: &str =
    "this contact changed since it was loaded, so nothing was saved; \
                                    reload the contacts and try again";

/// The entries of one kind for the values the user left in the form, or `None` when those are the
/// ones the contact has, or the ones a list showed of it. The form has a line for every entry it was
/// given, emptied or not: fewer lines than entries, or more entries than a list holds, means some
/// were not on screen, and the edit is refused. A line that still holds its value keeps its entry,
/// then a value that moved takes its own with it. A changed value takes the entry that stood in its
/// place.
fn edited_entries(current: &[Value], wanted: &[String]) -> Result<Option<Vec<Value>>, String> {
    let all_listed = current.len() <= LISTED_ENTRIES;
    let shown = current.iter().take(LISTED_ENTRIES).map(value_of);
    let current: Vec<&Value> = current.iter().filter(|e| !value_of(e).is_empty()).collect();
    let wanted: Vec<&str> = wanted.iter().map(|value| value.trim()).collect();
    let filled = wanted.iter().copied().filter(|value| !value.is_empty());
    if current
        .iter()
        .map(|entry| value_of(entry))
        .eq(filled.clone())
        || shown.filter(|value| !value.is_empty()).eq(filled)
    {
        return Ok(None);
    }
    if !all_listed {
        return Err(
            "this contact has more addresses or numbers than can be shown here, so nothing was \
             saved; edit it in Google Contacts"
                .into(),
        );
    }
    if wanted.len() < current.len() {
        return Err(CHANGED_SINCE_LOADED.into());
    }
    let mut left: Vec<Option<&Value>> = current.iter().copied().map(Some).collect();
    let mut kept: Vec<Option<&Value>> = wanted
        .iter()
        .enumerate()
        .map(|(place, value)| {
            left.get_mut(place)?
                .take_if(|entry| value_of(entry) == *value)
        })
        .collect();
    for (value, entry) in wanted.iter().zip(&mut kept) {
        if entry.is_none() {
            *entry = left
                .iter_mut()
                .find(|other| other.is_some_and(|other| value_of(other) == *value))
                .and_then(Option::take);
        }
    }
    for (place, entry) in kept.iter_mut().enumerate() {
        if entry.is_none() {
            *entry = left.get_mut(place).and_then(Option::take);
        }
    }
    let filled = wanted
        .iter()
        .zip(kept)
        .filter(|(value, _)| !value.is_empty());
    let written = filled.filter_map(|(value, entry)| {
        let Some(entry) = entry else {
            return Some(json!({ "value": value }));
        };
        let unchanged = value_of(entry) == *value;
        if !is_saved(entry) {
            return (!unchanged).then(|| json!({ "value": value }));
        }
        let mut entry = writable(entry);
        if !unchanged {
            entry["value"] = json!(value);
        }
        Some(entry)
    });
    Ok(Some(written.collect()))
}

/// The fields of `person` that the form changed, as the body of the update.
fn contact_changes(
    person: &Value,
    name: &str,
    emails: &[String],
    phones: &[String],
) -> Result<Map<String, Value>, String> {
    let mut changes = Map::new();
    let current = person["names"][0]["displayName"]
        .as_str()
        .unwrap_or_default();
    if current.trim() != name.trim() {
        let mut names = Vec::new();
        if !name.trim().is_empty() {
            let mut written = Map::new();
            written.insert("unstructuredName".into(), json!(name.trim()));
            // How the name is spoken is not in the form.
            let saved = entries(person, "names")
                .iter()
                .find(|entry| is_saved(entry));
            for (key, value) in saved.and_then(Value::as_object).into_iter().flatten() {
                if key.starts_with("phonetic") {
                    written.insert(key.clone(), value.clone());
                }
            }
            names.push(Value::Object(written));
        }
        changes.insert("names".into(), Value::Array(names));
    }
    for (field, wanted) in [("emailAddresses", emails), ("phoneNumbers", phones)] {
        if let Some(list) = edited_entries(entries(person, field), wanted)? {
            changes.insert(field.into(), Value::Array(list));
        }
    }
    Ok(changes)
}

/// Write the fields in `changes`; nothing is sent when there are none. Google refuses a person that
/// changed since `etag` was read.
async fn write_changes(
    g: &Google,
    resource_name: &str,
    etag: &str,
    mut changes: Map<String, Value>,
) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let mask = changes.keys().cloned().collect::<Vec<_>>().join(",");
    changes.insert("etag".into(), json!(etag));
    let url = format!(
        "https://people.googleapis.com/v1/{resource_name}:updateContact?updatePersonFields={mask}"
    );
    match g.patch_json::<_, Value>(&url, &changes).await {
        // Google's answer to an `etag` that is not the contact's any more.
        Err(GoogleError::Http { status: 400, body })
            if body.contains("FAILED_PRECONDITION") || body.contains("failedPrecondition") =>
        {
            Err(CHANGED_SINCE_LOADED.into())
        }
        answer => answer.map(drop).map_err(String::from),
    }
}

/// Update an existing contact (requires its current `etag`): only the fields that changed are
/// written, and a phone number or address that stays keeps its label. `emails` and `phones` hold a
/// line for every one the contact was listed with, an emptied one as `""`; with fewer, or for a
/// contact with more than a list holds, a change to them is refused and nothing is written. Lines
/// left as they were listed are no change.
/// Writable scope.
#[allow(clippy::too_many_arguments)] // one argument per API field, as the host's call sites pass them
pub async fn update_contact(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    resource_name: &str,
    etag: &str,
    name: &str,
    emails: &[String],
    phones: &[String],
) -> Result<(), String> {
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let fields = "names,emailAddresses,phoneNumbers".to_string();
    let url = format!("https://people.googleapis.com/v1/{resource_name}");
    let person: Value = g
        .get_json(&url, &[("personFields", fields)])
        .await
        .map_err(String::from)?;
    let changes = contact_changes(&person, name, emails, phones)?;
    write_changes(&g, resource_name, etag, changes).await
}

/// Every field of a contact that can be written and may stand there more than once.
const LIST_FIELDS: [&str; 20] = [
    "addresses",
    "calendarUrls",
    "clientData",
    "emailAddresses",
    "events",
    "externalIds",
    "imClients",
    "interests",
    "locales",
    "locations",
    "memberships",
    "miscKeywords",
    "nicknames",
    "occupations",
    "organizations",
    "phoneNumbers",
    "relations",
    "sipAddresses",
    "urls",
    "userDefined",
];

/// What makes two entries of a field the same one: a phone number in any spelling, an address in
/// any case, a birthday by its date, everything else as a whole.
fn identity(field: &str, entry: &Value) -> String {
    match field {
        "emailAddresses" => value_of(entry).to_lowercase(),
        "phoneNumbers" => entry["canonicalForm"]
            .as_str()
            .unwrap_or_else(|| value_of(entry))
            .to_string(),
        "birthdays" if entry["date"].is_object() => entry["date"].to_string(),
        _ => {
            let mut entry = writable(entry);
            if let Some(fields) = entry.as_object_mut() {
                fields.remove("metadata");
            }
            entry.to_string()
        }
    }
}

fn display_name(person: &Value) -> &str {
    let name = person["names"][0]["displayName"].as_str();
    name.unwrap_or_default().trim()
}

/// The fields of `primary` that change when everything `duplicates` hold goes into it. A number or
/// address saved under two labels stays twice. Another name becomes a nickname, notes are put below
/// one another, and a phonetic spelling the kept name has no room for joins them. Contacts with two
/// birthdays or genders are refused, for one would go.
fn merged_changes(primary: &Value, duplicates: &[Value]) -> Result<Map<String, Value>, String> {
    let mut changes = Map::new();
    for field in LIST_FIELDS {
        let current = entries(primary, field);
        let mut list: Vec<Value> = current.iter().map(writable).collect();
        let mut held: Vec<String> = current.iter().map(|e| identity(field, e)).collect();
        let mut changed = false;
        for entry in duplicates.iter().flat_map(|d| entries(d, field)) {
            let id = identity(field, entry);
            let mut given = writable(entry);
            let agrees = |other: &Value| {
                given.as_object().into_iter().flatten().all(|(key, value)| {
                    key == "value"
                        || key == "metadata"
                        || other.get(key).is_none_or(|kept| kept == value)
                })
            };
            let same = held
                .iter()
                .zip(&list)
                .position(|(other, kept)| *other == id && agrees(kept));
            if let Some(place) = same {
                // The same number or address: what only the duplicate says about it, its label.
                for (key, value) in given.as_object().into_iter().flatten() {
                    if key != "metadata" && list[place].get(key).is_none() {
                        list[place][key.as_str()] = value.clone();
                        changed = true;
                    }
                }
                continue;
            }
            if let Some(fields) = given.as_object_mut().filter(|_| !list.is_empty()) {
                fields.remove("metadata");
            }
            list.push(given);
            held.push(id);
            changed = true;
        }
        if changed {
            changes.insert(field.into(), Value::Array(list));
        }
    }

    let all = || std::iter::once(primary).chain(duplicates);
    // Phonetic spellings the kept name does not take.
    let mut unspoken: Vec<String> = Vec::new();
    if let Some(named) = all().find(|person| !display_name(person).is_empty()) {
        let known = |name: &str| name.to_lowercase() == display_name(named).to_lowercase();
        let mut name = writable(&named["names"][0]);
        // How the name is spoken may be saved with a duplicate only.
        let mut spoken = false;
        for person in all().filter(|person| known(display_name(person))) {
            for (key, value) in person["names"][0].as_object().into_iter().flatten() {
                if key.starts_with("phonetic") && name.get(key).is_none() {
                    name[key.as_str()] = value.clone();
                    spoken = true;
                }
            }
        }
        for person in all() {
            let lost: Vec<&str> = person["names"][0]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, value)| key.starts_with("phonetic") && name.get(key) != Some(*value))
                .filter_map(|(_, value)| value.as_str())
                .collect();
            if !lost.is_empty() {
                let of = display_name(person);
                unspoken.push(format!("Phonetic name of {of}: {}", lost.join(", ")));
            }
        }
        if display_name(primary).is_empty() || spoken {
            changes.insert("names".into(), json!([name]));
        }
        let mut nicknames = match changes.get("nicknames") {
            Some(Value::Array(list)) => list.clone(),
            _ => entries(primary, "nicknames").iter().map(writable).collect(),
        };
        let had = nicknames.len();
        for other in all().map(display_name) {
            if !other.is_empty()
                && !known(other)
                && !nicknames
                    .iter()
                    .any(|nickname| value_of(nickname).to_lowercase() == other.to_lowercase())
            {
                nicknames.push(json!({ "value": other }));
            }
        }
        if nicknames.len() > had {
            changes.insert("nicknames".into(), Value::Array(nicknames));
        }
    }

    let mut notes: Vec<&str> = Vec::new();
    let written = all().map(|person| value_of(&person["biographies"][0]));
    for note in written.chain(unspoken.iter().map(String::as_str)) {
        // Whole paragraphs: "Owes me 10" is not in "Owes me 100".
        let paragraphs = |text: &str| format!("\n\n{text}\n\n");
        let wanted = paragraphs(note);
        if !note.is_empty() && !notes.iter().any(|kept| paragraphs(kept).contains(&wanted)) {
            notes.push(note);
        }
    }
    let note = notes.join("\n\n");
    if note != value_of(&primary["biographies"][0]) {
        changes.insert("biographies".into(), json!([{ "value": note }]));
    }

    for field in ["birthdays", "genders"] {
        let mut found = all().flat_map(|person| entries(person, field));
        let Some(first) = found.next() else {
            continue;
        };
        if found.any(|other| identity(field, other) != identity(field, first)) {
            return Err(format!(
                "the contacts have different {field}, so nothing was merged"
            ));
        }
        if entries(primary, field).is_empty() {
            changes.insert(field.into(), json!([writable(first)]));
        }
    }
    Ok(changes)
}

/// The contacts to merge as Google has them now, the one that stays first. One that is gone, or
/// that Google answers for with a contact already in the list, was merged before and is left out.
async fn people_to_merge(
    g: &Google,
    resource_name: &str,
    duplicates: &[String],
) -> Result<Vec<Value>, String> {
    let fields = format!(
        "{},names,biographies,birthdays,genders",
        LIST_FIELDS.join(",")
    );
    let query = [
        ("personFields", fields),
        ("sources", "READ_SOURCE_TYPE_CONTACT".to_string()),
    ];
    let mut people: Vec<Value> = Vec::new();
    for name in std::iter::once(resource_name).chain(duplicates.iter().map(String::as_str)) {
        let url = format!("https://people.googleapis.com/v1/{name}");
        let person: Value = match g.get_json(&url, &query).await {
            Err(GoogleError::Http { status: 404, .. }) if !people.is_empty() => continue,
            answer => answer.map_err(String::from)?,
        };
        if person["resourceName"].as_str().is_none_or(str::is_empty) {
            return Err("Google answered without the contact's name; nothing was merged".into());
        }
        if people
            .iter()
            .all(|other| other["resourceName"] != person["resourceName"])
        {
            people.push(person);
        }
    }
    Ok(people)
}

/// Put everything the contacts `duplicates` hold into `resource_name`, then delete them. Their
/// pictures are not carried over. Nothing is deleted unless the write went through; after a failed
/// deletion the same call can be made again. Writable scope.
pub async fn merge_contacts(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    resource_name: &str,
    duplicates: &[String],
) -> Result<(), String> {
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let people = people_to_merge(&g, resource_name, duplicates).await?;
    let Some((primary, duplicates)) = people.split_first() else {
        return Ok(());
    };
    let name_of = |person: &Value| {
        person["resourceName"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let changes = merged_changes(primary, duplicates)?;
    let etag = primary["etag"].as_str().unwrap_or_default();
    write_changes(&g, &name_of(primary), etag, changes).await?;
    for duplicate in duplicates {
        let url = format!(
            "https://people.googleapis.com/v1/{}:deleteContact",
            name_of(duplicate)
        );
        g.delete_no_content(&url).await.map_err(String::from)?;
    }
    Ok(())
}

/// Delete a personal contact by resource name. Writable scope.
pub async fn delete_contact(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    resource_name: &str,
) -> Result<(), String> {
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    let url = format!("https://people.googleapis.com/v1/{resource_name}:deleteContact");
    g.delete_no_content(&url).await.map_err(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn ada() -> Value {
        json!({
            "names": [{ "displayName": "Ada Example" }],
            "emailAddresses": [
                { "value": "ada@example.com", "type": "work", "formattedType": "Work",
                  "metadata": { "primary": true, "sourcePrimary": true, "source": { "type": "CONTACT" } } },
                { "value": "ada@profile.example.com", "metadata": { "source": { "type": "PROFILE" } } }
            ],
            "phoneNumbers": [
                { "value": "020 1", "canonicalForm": "+49201", "type": "mobile" },
                { "value": "020 2", "canonicalForm": "+49202", "type": "home" }
            ]
        })
    }

    #[test]
    fn an_edit_writes_only_what_changed_and_keeps_the_labels() {
        let emails = list(&["ada@example.com", "ada@profile.example.com"]);
        let phones = list(&["020 1", "020 2"]);
        let changes = |name, emails: &[String], phones: &[String]| {
            Value::Object(contact_changes(&ada(), name, emails, phones).unwrap())
        };
        assert_eq!(changes("Ada Example", &emails, &phones), json!({}));
        assert_eq!(
            changes("Ada Sample", &emails, &phones),
            json!({ "names": [{ "unstructuredName": "Ada Sample" }] })
        );
        // One number changed, one added.
        assert_eq!(
            changes("Ada Example", &emails, &list(&["020 1", "020 9", "020 3"])),
            json!({ "phoneNumbers": [
                { "value": "020 1", "type": "mobile" },
                { "value": "020 9", "type": "home" },
                { "value": "020 3" }
            ] })
        );
        // The first one removed: the other keeps its own label.
        assert_eq!(
            changes("Ada Example", &emails, &list(&["", "020 2"])),
            json!({ "phoneNumbers": [{ "value": "020 2", "type": "home" }] })
        );
        // The first one emptied, the second changed, one added.
        assert_eq!(
            changes("Ada Example", &emails, &list(&["", "020 9", "020 3"])),
            json!({ "phoneNumbers": [{ "value": "020 9", "type": "home" }, { "value": "020 3" }] })
        );
        // What the profile says is not saved into the contact.
        let more = list(&[
            "ada@example.com",
            "ada@profile.example.com",
            "new@example.com",
        ]);
        assert_eq!(
            changes("Ada Example", &more, &phones),
            json!({ "emailAddresses": [
                { "value": "ada@example.com", "type": "work", "metadata": { "sourcePrimary": true } },
                { "value": "new@example.com" }
            ] })
        );
    }

    #[test]
    fn an_edit_that_did_not_see_every_entry_is_refused() {
        let numbers: Vec<String> = (0..101).map(|n| format!("020 {n}")).collect();
        let entries: Vec<Value> = numbers.iter().map(|n| json!({ "value": n })).collect();
        let person = json!({ "phoneNumbers": entries });
        let changes = |phones: &[String]| contact_changes(&person, "Ada Sample", &[], phones);
        // The first hundred, as the list showed them: only the name changes.
        assert_eq!(
            Value::Object(changes(&numbers[..100]).unwrap()),
            json!({ "names": [{ "unstructuredName": "Ada Sample" }] })
        );
        // One of them changed.
        let mut edited = numbers[..100].to_vec();
        edited[0] = "030 0".into();
        assert!(changes(&edited).is_err());
        // A line added to them would take the place of the one not shown.
        let mut added = numbers[..100].to_vec();
        added.push("030 1".into());
        assert!(changes(&added).is_err());
        assert!(contact_changes(&ada(), "Ada Example", &[], &[]).is_err());
    }

    #[test]
    fn a_line_left_alone_keeps_its_label_beside_the_same_value() {
        let twice = json!({ "phoneNumbers": [
            { "value": "020 1", "type": "work" },
            { "value": "020 1", "type": "home" }
        ] });
        let phones = list(&["020 9", "020 1"]);
        assert_eq!(
            Value::Object(contact_changes(&twice, "", &[], &phones).unwrap()),
            json!({ "phoneNumbers": [
                { "value": "020 9", "type": "work" },
                { "value": "020 1", "type": "home" }
            ] })
        );
    }

    #[test]
    fn a_merge_keeps_how_a_duplicate_of_the_same_name_is_spoken() {
        let primary = json!({ "names": [
            { "displayName": "Ada Example", "phoneticGivenName": "AY-da" }
        ] });
        let duplicate = json!({ "names": [{
            "displayName": "ada example",
            "phoneticGivenName": "AH-da",
            "phoneticFamilyName": "ig-ZAM-pul"
        }] });
        let merged = merged_changes(&primary, &[duplicate]).unwrap();
        assert_eq!(
            Value::Object(merged),
            json!({
                "names": [{
                    "displayName": "Ada Example",
                    "phoneticGivenName": "AY-da",
                    "phoneticFamilyName": "ig-ZAM-pul"
                }],
                "biographies": [{ "value": "Phonetic name of ada example: AH-da" }]
            })
        );
    }

    #[test]
    fn a_merge_keeps_both_labels_and_both_notes() {
        let primary = json!({
            "emailAddresses": [{ "value": "ada@example.com", "type": "work" }],
            "biographies": [{ "value": "Owes me 100" }]
        });
        let duplicate = json!({
            "emailAddresses": [{ "value": "ada@example.com", "type": "Mum's shop" }],
            "biographies": [{ "value": "Owes me 10" }]
        });
        let duplicates = std::slice::from_ref(&duplicate);
        let merged = merged_changes(&primary, duplicates).unwrap();
        assert_eq!(
            Value::Object(merged.clone()),
            json!({
                "emailAddresses": [
                    { "value": "ada@example.com", "type": "work" },
                    { "value": "ada@example.com", "type": "Mum's shop" }
                ],
                "biographies": [{ "value": "Owes me 100\n\nOwes me 10" }]
            })
        );
        let repeated = merged_changes(&Value::Object(merged), duplicates).unwrap();
        assert!(repeated.is_empty(), "{repeated:?}");
    }

    #[test]
    fn a_merge_carries_everything_over_and_repeats_nothing() {
        let duplicate = json!({
            "names": [{ "displayName": "A. Example" }],
            "emailAddresses": [{ "value": "ADA@example.com" }, { "value": "ada@home.example.com", "type": "home" }],
            "phoneNumbers": [{ "value": "+49 201", "canonicalForm": "+49201", "type": "work" }],
            "organizations": [{ "name": "Example Ltd", "title": "Engineer" }],
            "addresses": [{ "streetAddress": "1 Example Street", "type": "home" }],
            "biographies": [{ "value": "Met in May" }],
            "birthdays": [{ "date": { "month": 5, "day": 1 } }]
        });
        let mut primary = ada();
        primary["biographies"] = json!([{ "value": "Plays chess" }]);
        primary["phoneNumbers"] = json!([{ "value": "020 1", "canonicalForm": "+49201" }]);
        let merged = merged_changes(&primary, std::slice::from_ref(&duplicate)).unwrap();
        let mut fields: Vec<&str> = merged.keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "addresses",
                "biographies",
                "birthdays",
                "emailAddresses",
                "nicknames",
                "organizations",
                "phoneNumbers"
            ]
        );
        assert_eq!(merged["emailAddresses"].as_array().unwrap().len(), 3);
        assert_eq!(merged["emailAddresses"][0]["type"], "work");
        assert_eq!(merged["organizations"][0]["title"], "Engineer");
        assert_eq!(merged["nicknames"], json!([{ "value": "A. Example" }]));
        assert_eq!(
            merged["phoneNumbers"],
            json!([{ "value": "020 1", "type": "work" }])
        );
        assert_eq!(
            merged["biographies"][0]["value"],
            "Plays chess\n\nMet in May"
        );

        // Merged again after a deletion that failed, nothing is added twice.
        let mut again = primary.clone();
        for (field, value) in &merged {
            again[field.as_str()] = value.clone();
        }
        again["phoneNumbers"][0]["canonicalForm"] = json!("+49201");
        let repeated = merged_changes(&again, std::slice::from_ref(&duplicate)).unwrap();
        assert!(repeated.is_empty(), "{repeated:?}");

        primary["birthdays"] = json!([{ "date": { "month": 6, "day": 2 } }]);
        assert!(merged_changes(&primary, &[duplicate]).is_err());
    }
}
