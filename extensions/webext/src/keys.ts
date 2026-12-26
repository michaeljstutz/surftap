// The extension's Ed25519 key lives in IndexedDB because `storage.local`
// cannot hold a `CryptoKey`. The private key is non-extractable.

const DB_NAME = 'surftap';
const STORE = 'keys';
const KEY_ID = 'extension';

/** The stored key pair, or a new one if none exists. */
export async function loadOrCreateKeyPair(): Promise<CryptoKeyPair> {
  const existing = await request<CryptoKeyPair | undefined>('readonly', (store) =>
    store.get(KEY_ID),
  );
  if (existing) {
    return existing;
  }
  const created = (await crypto.subtle.generateKey('Ed25519', false, [
    'sign',
    'verify',
  ])) as CryptoKeyPair;
  try {
    await request('readwrite', (store) => store.add(created, KEY_ID));
  } catch (error) {
    // Another caller stored a key first; use that one.
    if (!(error instanceof DOMException && error.name === 'ConstraintError')) {
      throw error;
    }
    return (await loadKeyPair()) ?? Promise.reject(error);
  }
  return created;
}

export async function loadKeyPair(): Promise<CryptoKeyPair | undefined> {
  return request<CryptoKeyPair | undefined>('readonly', (store) => store.get(KEY_ID));
}

/** Deletes the key; the next pairing creates a new identity. */
export async function deleteKeyPair(): Promise<void> {
  await request('readwrite', (store) => store.delete(KEY_ID));
}

function open(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const opening = indexedDB.open(DB_NAME, 1);
    opening.onupgradeneeded = () => opening.result.createObjectStore(STORE);
    opening.onsuccess = () => resolve(opening.result);
    opening.onerror = () => reject(opening.error);
  });
}

async function request<T>(
  mode: IDBTransactionMode,
  operation: (store: IDBObjectStore) => IDBRequest,
): Promise<T> {
  const db = await open();
  try {
    return await new Promise<T>((resolve, reject) => {
      const transaction = db.transaction(STORE, mode);
      const pending = operation(transaction.objectStore(STORE));
      transaction.oncomplete = () => resolve(pending.result as T);
      transaction.onerror = () => reject(pending.error ?? transaction.error);
      transaction.onabort = () => reject(transaction.error ?? new Error('key storage aborted'));
    });
  } finally {
    db.close();
  }
}
