create table "estate" (
    "id" uuid not null primary key,
    "name" varchar not null
);

create table "building" (
    "id" uuid not null primary key,
    "estate_id" uuid not null,
    "name" varchar not null,
    constraint "fk-building-estate_id" foreign key ("estate_id") references "estate" ("id")
);

create table "estate_member" (
    "user_id" uuid not null,
    "estate_id" uuid not null,
    primary key ("user_id", "estate_id"),
    constraint "fk-estate_member-estate_id" foreign key ("estate_id") references "estate" ("id") on delete cascade
);

create table "building_member" (
    "user_id" uuid not null,
    "building_id" uuid not null,
    primary key ("user_id", "building_id"),
    constraint "fk-building_member-building_id" foreign key ("building_id") references "building" ("id") on delete cascade
);
