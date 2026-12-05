import { MemfsFrontendFS, StorageBackend, StorageEntry, ChangeSet } from './memfs-frontend.cjs';
import '../interface-CE0YfSSO.cjs';

interface Memfs2OpfsOptions {
    /**
     * Maximum number of files written to OPFS concurrently during a flush.
     */
    maxConcurrentWrites?: number;
    debug?: boolean;
}
/**
 * Storage backend that mirrors PGDATA in an OPFS directory.
 * Unlike OPFS-AHP, no OPFS file handles are kept open between flushes, except
 * for the sync access handles of the current WAL segments.
 */
declare class OpfsBackend implements StorageBackend {
    #private;
    readonly dataDir: string;
    readonly maxConcurrentWrites: number;
    constructor(dataDir: string, { maxConcurrentWrites, }?: Pick<Memfs2OpfsOptions, 'maxConcurrentWrites'>);
    init(): Promise<void>;
    load(): AsyncIterable<StorageEntry>;
    apply(changes: ChangeSet, { relaxedDurability }: {
        relaxedDurability: boolean;
    }): Promise<void>;
    close(): Promise<void>;
}
/**
 * PGlite MEMFS to OPFS filesystem: a MEMFS frontend with an OPFS backend.
 */
declare class Memfs2OpfsFS extends MemfsFrontendFS {
    readonly dataDir: string;
    constructor(dataDir: string, options?: Memfs2OpfsOptions);
}

export { Memfs2OpfsFS, type Memfs2OpfsOptions, OpfsBackend };
