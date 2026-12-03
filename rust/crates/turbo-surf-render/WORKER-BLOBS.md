# Worker Blob and File

Dedicated workers expose realm-owned `Blob` and `File` constructors, immutable byte storage, byte and text streams, object URLs, and native structured clone. The source-pinned Chrome 156.0.8078.47 control checks interface descriptors, member order, bytes, slices, file metadata, errors, streams, and URL reads.

Clones carry copied bytes, MIME type, and optional file metadata through Surf's native graph serializer. The destination reconstructs its own prototypes; source wrappers and functions never cross the boundary. Worker messages charge these bytes against the existing queue budget. Input iterators and option getters are read once, and internal copying does not expose private chunks to a replaced array iterator.

Object URLs use the creator's storage key. Terminating a worker revokes URLs created by that worker while preserving creator and peer URLs. Fetch bodies accept Blob bytes, and `Response.blob()` reconstructs a destination-owned Blob with the response MIME type. `FileReader` and `FileReaderSync` remain unavailable in workers.
