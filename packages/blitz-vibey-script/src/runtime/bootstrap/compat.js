    // `compatUse(id)`: count one use of a fake or partial API. Every id is an
    // entry of the registry in src/compat.rs (a test checks both ways).
    const compatCounter = __blitz_compat;
    const compatUse = (id) => {
        compatCounter(id);
    };
