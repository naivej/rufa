-- Table definitions from a new v2.71.0 tools.pyfa.saved_fit disposable profile.
-- Keep in sync with Pyfa's user_version. No account or profile data.
PRAGMA user_version=51;
CREATE TABLE implants (
    "ID" INTEGER NOT NULL,
    "itemID" INTEGER,
    active BOOLEAN,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID")
);
CREATE TABLE "ssoCharacter" (
    "ID" INTEGER NOT NULL,
    client VARCHAR NOT NULL,
    "characterID" INTEGER NOT NULL,
    "characterName" VARCHAR NOT NULL,
    server VARCHAR NOT NULL,
    "refreshToken" VARCHAR NOT NULL,
    "accessToken" VARCHAR NOT NULL,
    "accessTokenExpires" DATETIME NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    CONSTRAINT "uix_client_server_characterID" UNIQUE (client, server, "characterID"),
    CONSTRAINT "uix_client_server_characterName" UNIQUE (client, server, "characterName")
);
CREATE TABLE "implantSets" (
    "ID" INTEGER NOT NULL,
    name VARCHAR NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID")
);
CREATE TABLE miscdata (
    "fieldName" VARCHAR NOT NULL,
    "fieldValue" VARCHAR,
    PRIMARY KEY ("fieldName")
);
CREATE TABLE overrides (
    "itemID" INTEGER NOT NULL,
    "attrID" INTEGER NOT NULL,
    value FLOAT NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("itemID", "attrID")
);
CREATE TABLE prices (
    "typeID" INTEGER NOT NULL,
    price FLOAT,
    time INTEGER NOT NULL,
    status INTEGER NOT NULL,
    PRIMARY KEY ("typeID")
);
CREATE TABLE users (
    "ID" INTEGER NOT NULL,
    username VARCHAR NOT NULL,
    password VARCHAR NOT NULL,
    admin BOOLEAN NOT NULL,
    PRIMARY KEY ("ID"),
    UNIQUE (username)
);
CREATE TABLE "implantSetMap" (
    "setID" INTEGER,
    "implantID" INTEGER NOT NULL,
    PRIMARY KEY ("implantID"),
    FOREIGN KEY("setID") REFERENCES "implantSets" ("ID"),
    FOREIGN KEY("implantID") REFERENCES implants ("ID")
);
CREATE TABLE characters (
    "ID" INTEGER NOT NULL,
    name VARCHAR NOT NULL,
    "defaultLevel" INTEGER,
    "alphaCloneID" INTEGER,
    "ownerID" INTEGER,
    "secStatus" FLOAT,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("ownerID") REFERENCES users ("ID")
);
CREATE TABLE "damagePatterns" (
    "ID" INTEGER NOT NULL,
    name VARCHAR,
    "emAmount" FLOAT,
    "thermalAmount" FLOAT,
    "kineticAmount" FLOAT,
    "explosiveAmount" FLOAT,
    "ownerID" INTEGER,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("ownerID") REFERENCES users ("ID")
);
CREATE TABLE "targetResists" (
    "ID" INTEGER NOT NULL,
    name VARCHAR,
    "emAmount" FLOAT,
    "thermalAmount" FLOAT,
    "kineticAmount" FLOAT,
    "explosiveAmount" FLOAT,
    "maxVelocity" FLOAT,
    "signatureRadius" FLOAT,
    radius FLOAT,
    hp FLOAT,
    "ownerID" INTEGER,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("ownerID") REFERENCES users ("ID")
);
CREATE TABLE "charImplants" (
    "charID" INTEGER,
    "implantID" INTEGER NOT NULL,
    PRIMARY KEY ("implantID"),
    FOREIGN KEY("charID") REFERENCES characters ("ID"),
    FOREIGN KEY("implantID") REFERENCES implants ("ID")
);
CREATE TABLE "ssoCharacterMap" (
    "characterID" INTEGER NOT NULL,
    "ssoCharacterID" INTEGER NOT NULL,
    PRIMARY KEY ("characterID", "ssoCharacterID"),
    FOREIGN KEY("characterID") REFERENCES characters ("ID"),
    FOREIGN KEY("ssoCharacterID") REFERENCES "ssoCharacter" ("ID")
);
CREATE TABLE fits (
    "ID" INTEGER NOT NULL,
    "ownerID" INTEGER,
    "shipID" INTEGER NOT NULL,
    name VARCHAR NOT NULL,
    timestamp INTEGER NOT NULL,
    "characterID" INTEGER,
    "damagePatternID" INTEGER,
    "builtinDamagePatternID" INTEGER,
    booster BOOLEAN NOT NULL,
    "targetResistsID" INTEGER,
    "builtinTargetResistsID" INTEGER,
    "modeID" INTEGER,
    "implantLocation" INTEGER NOT NULL,
    notes VARCHAR,
    "ignoreRestrictions" BOOLEAN,
    created DATETIME,
    modified DATETIME,
    "systemSecurity" INTEGER,
    "pilotSecurity" FLOAT,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("ownerID") REFERENCES users ("ID"),
    FOREIGN KEY("characterID") REFERENCES characters ("ID"),
    FOREIGN KEY("damagePatternID") REFERENCES "damagePatterns" ("ID"),
    FOREIGN KEY("targetResistsID") REFERENCES "targetResists" ("ID")
);
CREATE TABLE "characterSkills" (
    "characterID" INTEGER NOT NULL,
    "itemID" INTEGER NOT NULL,
    "_Skill__level" INTEGER,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("characterID", "itemID"),
    FOREIGN KEY("characterID") REFERENCES characters ("ID")
);
CREATE TABLE boosters (
    "ID" INTEGER NOT NULL,
    "itemID" INTEGER,
    "fitID" INTEGER NOT NULL,
    active BOOLEAN,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE cargo (
    "ID" INTEGER NOT NULL,
    "fitID" INTEGER NOT NULL,
    "itemID" INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE "fitImplants" (
    "fitID" INTEGER,
    "implantID" INTEGER NOT NULL,
    PRIMARY KEY ("implantID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID"),
    FOREIGN KEY("implantID") REFERENCES implants ("ID")
);
CREATE TABLE drones (
    "groupID" INTEGER NOT NULL,
    "fitID" INTEGER NOT NULL,
    "itemID" INTEGER NOT NULL,
    "baseItemID" INTEGER,
    "mutaplasmidID" INTEGER,
    amount INTEGER NOT NULL,
    "amountActive" INTEGER NOT NULL,
    projected BOOLEAN,
    created DATETIME,
    modified DATETIME,
    "projectionRange" FLOAT,
    PRIMARY KEY ("groupID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE fighters (
    "groupID" INTEGER NOT NULL,
    "fitID" INTEGER NOT NULL,
    "itemID" INTEGER NOT NULL,
    active BOOLEAN,
    amount INTEGER NOT NULL,
    projected BOOLEAN,
    created DATETIME,
    modified DATETIME,
    "projectionRange" FLOAT,
    PRIMARY KEY ("groupID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE modules (
    "ID" INTEGER NOT NULL,
    "fitID" INTEGER NOT NULL,
    "itemID" INTEGER,
    "baseItemID" INTEGER,
    "mutaplasmidID" INTEGER,
    "dummySlot" INTEGER,
    "chargeID" INTEGER,
    state INTEGER CHECK (state <= 2) CHECK (state >= -1),
    projected BOOLEAN NOT NULL,
    position INTEGER,
    created DATETIME,
    modified DATETIME,
    "spoolType" INTEGER,
    "spoolAmount" FLOAT,
    "projectionRange" FLOAT,
    PRIMARY KEY ("ID"),
    CHECK (("dummySlot" = NULL OR "itemID" = NULL) AND "dummySlot" != "itemID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE "projectedFits" (
    "sourceID" INTEGER NOT NULL,
    "victimID" INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    active BOOLEAN NOT NULL,
    created DATETIME,
    modified DATETIME,
    "projectionRange" FLOAT,
    PRIMARY KEY ("sourceID", "victimID"),
    FOREIGN KEY("sourceID") REFERENCES fits ("ID"),
    FOREIGN KEY("victimID") REFERENCES fits ("ID")
);
CREATE TABLE "commandFits" (
    "boosterID" INTEGER NOT NULL,
    "boostedID" INTEGER NOT NULL,
    active BOOLEAN NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("boosterID", "boostedID"),
    FOREIGN KEY("boosterID") REFERENCES fits ("ID"),
    FOREIGN KEY("boostedID") REFERENCES fits ("ID")
);
CREATE TABLE "commandLinks" (
    "ID" INTEGER NOT NULL,
    "fitID" INTEGER NOT NULL,
    "linkType" VARCHAR NOT NULL,
    strength INTEGER NOT NULL,
    mindlink BOOLEAN NOT NULL,
    active BOOLEAN NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("ID"),
    FOREIGN KEY("fitID") REFERENCES fits ("ID")
);
CREATE TABLE "boosterSideEffects" (
    "boosterID" INTEGER NOT NULL,
    "effectID" INTEGER NOT NULL,
    active BOOLEAN,
    PRIMARY KEY ("boosterID", "effectID"),
    FOREIGN KEY("boosterID") REFERENCES boosters ("ID")
);
CREATE TABLE "fightersAbilities" (
    "groupID" INTEGER NOT NULL,
    "effectID" INTEGER NOT NULL,
    active BOOLEAN,
    PRIMARY KEY ("groupID", "effectID"),
    FOREIGN KEY("groupID") REFERENCES fighters ("groupID")
);
CREATE TABLE mutators (
    "moduleID" INTEGER NOT NULL,
    "attrID" INTEGER NOT NULL,
    value FLOAT NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("moduleID", "attrID"),
    FOREIGN KEY("moduleID") REFERENCES modules ("ID")
);
CREATE TABLE "mutatorsDrones" (
    "groupID" INTEGER NOT NULL,
    "attrID" INTEGER NOT NULL,
    value FLOAT NOT NULL,
    created DATETIME,
    modified DATETIME,
    PRIMARY KEY ("groupID", "attrID"),
    FOREIGN KEY("groupID") REFERENCES drones ("groupID")
);
