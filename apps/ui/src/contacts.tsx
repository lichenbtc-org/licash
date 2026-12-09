// Contacts, after Android's Contacts.kt: the people the wallet pays, by name,
// each a payment code kept. Picked on Send to pay; kept from a payment's
// Details (SaveContact); named on Activity's rows. Edited on their own page.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { keyOf, signOf } from "./everyday";
import { Icon } from "./icons";
import { Button, Copy, Entry, Field, Group, Problem, Sheet, Say, TopBar } from "./parts";
import { useRouter } from "./router";
import type { Activity, Contact } from "./types";

/** The contact of each line of the history that has one, by `kind:id`. */
export function useContactNames(lines: Activity[] | null): Record<string, string> {
  const core = useCore();
  const state = useHostState();
  const [names, setNames] = useState<Record<string, string>>({});
  const revision = state?.revision ?? -1;
  // By what the lines are, not by the array: a caller may make one at each render.
  const key = lines ? JSON.stringify(lines) : "";
  useEffect(() => {
    if (!core.caps.contacts || !lines?.length) return;
    let current = true;
    core.call<(string | null)[]>("contacts_of", { lines }).then(
      (found) => {
        if (!current) return;
        const by: Record<string, string> = {};
        found.forEach((name, i) => name && (by[keyOf(lines[i]!)] = name));
        setNames(by);
      },
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, key, revision]);
  return names;
}

/**
 * After a payment to the code `code`, or by its wallet if `payer`: whom, if a
 * contact, else keeping it as one. `saved` is called once it is kept, for a
 * screen with nothing more to show to leave (Contacts.kt `onSaved`).
 */
export function SaveContact(props: { code: string; payer?: boolean; saved?: () => void }) {
  const core = useCore();
  const [known, setKnown] = useState<Contact | null | undefined>(undefined);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [failure, setFailure] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    core.call<Contact | null>("contact_of", { code: props.code }).then(
      (c) => current && setKnown(c),
      () => current && setKnown(null),
    );
    return () => {
      current = false;
    };
  }, [core, props.code]);
  if (known === undefined) return null;
  const save = async () => {
    try {
      setKnown(await core.call<Contact>("save_contact", { name: name.trim(), code: props.code }));
      setNaming(false);
      props.saved?.();
    } catch (e) {
      setFailure(failureOf(e).message);
    }
  };
  if (known) {
    return (
      <p class="quiet" data-testid="contact">
        {props.payer ? "From" : "To"} {known.name}
      </p>
    );
  }
  if (!naming) {
    return (
      <div class="actions row">
        <Button label="Save as a contact" kind="quiet" onClick={() => setNaming(true)} testid="save-contact" />
      </div>
    );
  }
  return (
    <div class="stack">
      <Field label="Their name">
        <input value={name} onInput={(e) => setName(e.currentTarget.value)} autoComplete="off" data-testid="contact-name" />
      </Field>
      {failure ? <Problem title="Couldn't save" failure={failure} /> : null}
      <Button label="Save" onClick={save} disabled={!name.trim()} testid="save-contact-name" />
    </div>
  );
}

/** How many contacts show before the rest are behind "All contacts" (Contacts.kt `INLINE_CONTACTS`). */
const INLINE_CONTACTS = 3;

/**
 * The `limit` contacts to show first: those paid most recently, as the history
 * says (`names` are its lines' contacts, by line, newest first), then the rest
 * in the order the wallet gives them (Contacts.kt `recentContacts`).
 */
export function recentContacts(contacts: Contact[], history: Activity[], names: Record<string, string>, limit = INLINE_CONTACTS): Contact[] {
  const byName = new Map(contacts.map((c) => [c.name, c]));
  const paid = history.filter((a) => signOf(a.kind) === "−").map((a) => names[keyOf(a)]);
  const recent = [...new Set(paid)].flatMap((n) => (n && byName.has(n) ? [byName.get(n)!] : []));
  return [...new Set([...recent, ...contacts])].slice(0, limit);
}

/** The contacts with `query` in their name, whatever its case: all while it is blank (Contacts.kt `matching`). */
export const matching = (all: Contact[], query: string): Contact[] => all.filter((c) => c.name.toLowerCase().includes(query.trim().toLowerCase()));

/** The contacts to pay, by name: the last paid first, the rest behind "All contacts", which searches them; a tap picks one; none, nothing. */
export function ContactPicker(props: { pick: (c: Contact) => void }) {
  const core = useCore();
  const contacts = useAnswer<Contact[]>("contacts");
  const history = useAnswer<Activity[]>("history");
  const names = useContactNames(history);
  const [all, setAll] = useState(false);
  const [query, setQuery] = useState("");
  if (!core.caps.contacts || !contacts?.length) return null;
  const recent = recentContacts(contacts, history ?? [], names);
  const row = (c: Contact, pick: () => void) => <Entry key={c.name} title={c.name} icon="person" onClick={pick} testid={`contact ${c.name}`} />;
  const close = () => {
    setAll(false);
    setQuery("");
  };
  return (
    <>
      <Group title="Contacts">
        {recent.map((c) => row(c, () => props.pick(c)))}
        {contacts.length > recent.length ? <Entry title="All contacts" onClick={() => setAll(true)} testid="all-contacts" /> : null}
      </Group>
      {all ? (
        <Sheet title="Contacts" close={close}>
          <Field label="Search">
            <input value={query} onInput={(e) => setQuery(e.currentTarget.value)} autoComplete="off" data-testid="contact-search" />
          </Field>
          {matching(contacts, query).map((c) =>
            row(c, () => {
              close();
              props.pick(c);
            }),
          )}
          {!matching(contacts, query).length ? <p class="quiet center">No one by that name</p> : null}
        </Sheet>
      ) : null}
    </>
  );
}

/** The page of contacts: add one, rename or forget one. */
export function Contacts() {
  const core = useCore();
  const router = useRouter();
  const [again, setAgain] = useState(0);
  const contacts = useAnswer<Contact[]>("contacts", undefined, again);
  const [editing, setEditing] = useState<{ from: Contact | null } | null>(null);
  const [forgetting, setForgetting] = useState<Contact | null>(null);
  return (
    <main class="page" data-testid="contacts-page">
      <TopBar title="Contacts" back={() => router.pop()}>
        <button class="icon-button" aria-label="Add a contact" onClick={() => setEditing({ from: null })} data-testid="add-contact">
          <Icon name="add" />
        </button>
      </TopBar>
      {contacts && contacts.length ? (
        <Group>
          {contacts.map((c) => (
            <div class="contact-row" key={c.name} data-testid={`contact ${c.name}`}>
              <Entry title={c.name} sub={undefined} icon="person" />
              <button class="icon-button small" aria-label={`Rename ${c.name}`} onClick={() => setEditing({ from: c })}>
                <Icon name="edit" size={20} />
              </button>
              <button class="icon-button small" aria-label={`Forget ${c.name}`} onClick={() => setForgetting(c)}>
                <Icon name="close" size={20} />
              </button>
            </div>
          ))}
        </Group>
      ) : contacts ? (
        <p class="empty">No contacts yet. Save one after paying, or add one here.</p>
      ) : null}
      {editing ? (
        <Edit
          from={editing.from}
          close={() => setEditing(null)}
          done={() => {
            setEditing(null);
            setAgain((n) => n + 1);
          }}
          contacts={contacts ?? []}
        />
      ) : null}
      {forgetting ? (
        <Sheet title={`Forget ${forgetting.name}?`} close={() => setForgetting(null)}>
          <Say text="Their address is forgotten: to pay them again, scan it again." />
          <Button
            label="Forget"
            kind="danger"
            testid="forget-contact"
            onClick={async () => {
              await core.call("remove_contact", { name: forgetting.name });
              setForgetting(null);
              setAgain((n) => n + 1);
            }}
          />
        </Sheet>
      ) : null}
    </main>
  );
}


/** A sheet to add a contact (a name and a code), or to rename one (its code saved under the new name). */
function Edit(props: { from: Contact | null; contacts: Contact[]; close: () => void; done: () => void }) {
  const core = useCore();
  const [name, setName] = useState(props.from?.name ?? "");
  const [code, setCode] = useState(props.from?.code ?? "");
  const [failure, setFailure] = useState<string | null>(null);
  const taken = props.contacts.some((c) => c.name.toLowerCase() === name.trim().toLowerCase() && c.name !== props.from?.name);
  const save = async () => {
    setFailure(null);
    try {
      const to = name.trim();
      if (props.from && to === props.from.name) return props.close();
      // The same code saved under a new name renames its contact in place.
      await core.call("save_contact", { name: to, code: code.trim() });
      props.done();
    } catch (e) {
      setFailure(failureOf(e).message);
    }
  };
  return (
    <Sheet title={props.from ? "Rename contact" : "Add a contact"} close={props.close}>
      <Field label="Their name">
        <input value={name} onInput={(e) => setName(e.currentTarget.value)} autoComplete="off" data-testid="contact-name" />
      </Field>
      {props.from ? <Copy text={props.from.code} /> : (
        <Field label="Their payment code">
          <textarea rows={3} value={code} onInput={(e) => setCode(e.currentTarget.value)} spellcheck={false} autoComplete="off" data-testid="contact-code" />
        </Field>
      )}
      {taken ? <p class="quiet">A contact has that name already.</p> : null}
      {failure ? <Problem title="Couldn't save" failure={failure} /> : null}
      <Button label="Save" onClick={save} disabled={!name.trim() || !code.trim() || taken} testid="save-contact-name" />
    </Sheet>
  );
}
