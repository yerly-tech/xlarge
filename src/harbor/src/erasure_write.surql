RETURN {
    FOR $copy IN $copies {
        LET $id = type::record('erasure_copy', [$copy.tenant, $copy.entry]);
        IF !record::exists($id) {
            CREATE $id SET tenant = $copy.tenant, entry = $copy.entry,
                number = $copy.number, at = <datetime> $copy.at,
                kind = $copy.kind, record = $copy.record, fields = $copy.fields,
                reason = $copy.reason, request = $copy.request ?? NONE,
                requested_by = $copy.requested_by, decided_by = $copy.decided_by,
                controller = $copy.controller;
        };
    };
    RETURN true;
};
