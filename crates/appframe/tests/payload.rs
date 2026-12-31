use appframe::payload;
use appframe::schema::Schema;
use appframe::schema::SchemaExpr;
use appframe::schema::SchemaField;
use appframe::schema::SchemaRegistry;
use appframe::sdk::EmitOptions;
use appframe::sdk::TimestampTarget;
use appframe::sdk::emit_ts_types_module;
use appframe::sdk::zod;
use serde_json::json;

fn assert_payload_traits<T>()
where
    T: std::fmt::Debug
        + Clone
        + PartialEq
        + Eq
        + serde::Serialize
        + for<'de> serde::Deserialize<'de>
        + Schema,
{
}

#[test]
fn db_type_supplies_the_schema_only_for_newtypes() {
    #[payload]
    #[derive(appframe::validation::Validate, appframe::db::DbType)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    struct ContactAddress(#[validate(email)] String);

    #[payload]
    #[derive(appframe::db::DbType)]
    #[db(pgtype = "jsonb")]
    #[db(sqlite_type = "text")]
    struct Contact {
        address: ContactAddress,
    }

    assert_payload_traits::<ContactAddress>();
    assert_payload_traits::<Contact>();
    assert_eq!(
        ContactAddress::schema(),
        SchemaExpr::brand_primitive("ContactAddress", SchemaExpr::Email)
    );
    let value = json!({"address": "hello@example.com"});
    let contact: Contact = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(contact).unwrap(), value);
}

#[payload]
struct SynthPreset {
    name: String,
    octave: i32,
    filter_cutoff: Option<i32>,
    comment: Option<String>,
}

#[test]
fn struct_omission_round_trip_schema_ts_and_zod() {
    assert_payload_traits::<SynthPreset>();

    let sparse = SynthPreset {
        name: "Glass".to_owned(),
        octave: 4,
        filter_cutoff: None,
        comment: None,
    };
    let sparse_json = serde_json::to_value(&sparse).unwrap();
    assert_eq!(sparse_json, json!({ "name": "Glass", "octave": 4 }));
    assert_eq!(
        serde_json::from_value::<SynthPreset>(sparse_json).unwrap(),
        sparse
    );

    let full = SynthPreset {
        filter_cutoff: Some(1200),
        comment: Some("Warm lead".into()),
        ..sparse
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value["filter_cutoff"], 1200);
    assert_eq!(serde_json::from_value::<SynthPreset>(value).unwrap(), full);

    assert_eq!(
        SynthPreset::schema(),
        SchemaExpr::named(
            "SynthPreset",
            SchemaExpr::obj(
                vec![
                    SchemaField::new("name", SchemaExpr::String, false),
                    SchemaField::new("octave", SchemaExpr::Int, false),
                    SchemaField::new(
                        "filter_cutoff",
                        SchemaExpr::exact_optional(SchemaExpr::Int),
                        false,
                    ),
                    SchemaField::new(
                        "comment",
                        SchemaExpr::exact_optional(SchemaExpr::String),
                        false,
                    ),
                ],
                None,
            ),
            None,
        )
    );

    let mut reg = SchemaRegistry::empty();
    reg.register_type::<SynthPreset>().unwrap();
    reg.validate_refs().unwrap();

    let ts = emit_ts_types_module(&EmitOptions::default(), &reg);
    assert!(ts.contains("export type SynthPreset = {"));
    assert!(ts.contains("filter_cutoff?: number;"));
    assert!(ts.contains("comment?: string;"));

    let zod_inline = zod::render(&SynthPreset::schema(), TimestampTarget::default());
    assert!(zod_inline.contains("filter_cutoff: z.exactOptional(z.number().int()),"));
    assert!(zod_inline.contains("comment: z.exactOptional(z.string()),"));
}

fn serialize_opt_upper<S: serde::Serializer>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(text) => serializer.serialize_str(&text.to_ascii_uppercase()),
        None => serializer.serialize_none(),
    }
}

fn skip_none_or_blank(value: &Option<String>) -> bool {
    value.as_ref().is_none_or(String::is_empty)
}

#[payload]
#[derive(Default)]
#[serde(rename_all = "camelCase")]
struct ExportCue {
    #[serde(rename = "cueCode")]
    code: String,
    #[serde(serialize_with = "serialize_opt_upper")]
    tag: Option<String>,
    #[schema(optional)]
    #[serde(skip_serializing_if = "skip_none_or_blank")]
    memo: Option<String>,
    #[serde(default)]
    extra_label: Option<String>,
}

#[test]
fn explicit_serializers_and_omission_predicates_take_precedence() {
    let empty = ExportCue::default();
    assert_eq!(
        serde_json::to_value(&empty).unwrap(),
        json!({"cueCode": "", "tag": null})
    );
    let cue = ExportCue {
        code: "c1".into(),
        tag: Some("bass".into()),
        memo: Some(String::new()),
        extra_label: Some("alt".into()),
    };
    assert_eq!(
        serde_json::to_value(&cue).unwrap(),
        json!({"cueCode":"c1", "tag":"BASS", "extraLabel":"alt"})
    );
    let decoded: ExportCue = serde_json::from_value(json!({"cueCode": ""})).unwrap();
    assert_eq!(decoded, empty);
    let zod = zod::render(&ExportCue::schema(), TimestampTarget::default());
    assert!(zod.contains("tag: z.string().nullable()"));
    assert!(zod.contains("extraLabel: z.exactOptional(z.string())"));
}

#[payload]
#[derive(Default)]
struct QualifiedOptions {
    std_opt: std::option::Option<String>,
    core_opt: core::option::Option<i32>,
    rooted_std_opt: ::std::option::Option<bool>,
    rooted_core_opt: ::core::option::Option<String>,
}

#[test]
fn qualified_option_paths_omit_and_emit_exact_optional() {
    assert_payload_traits::<QualifiedOptions>();

    let empty = QualifiedOptions::default();
    let empty_json = serde_json::to_value(&empty).unwrap();
    assert_eq!(empty_json, json!({}));
    assert_eq!(
        serde_json::from_value::<QualifiedOptions>(empty_json).unwrap(),
        empty
    );

    let zod = zod::render(&QualifiedOptions::schema(), TimestampTarget::default());
    assert_eq!(zod.matches("z.exactOptional(").count(), 4);
}

#[payload]
struct StereoSample(Option<i32>, Option<String>);

#[payload]
#[derive(Default)]
enum SignalPacket {
    #[default]
    Idle,
    Track {
        title: String,
        subtitle: Option<String>,
        tempo: std::option::Option<u32>,
    },
    Window(Option<i32>, Option<String>),
}

#[test]
fn enums_and_tuples_only_omit_named_fields() {
    assert_payload_traits::<StereoSample>();
    assert_payload_traits::<SignalPacket>();

    let sample = StereoSample(None, Some("left".to_owned()));
    let sample_json = serde_json::to_value(&sample).unwrap();
    assert_eq!(sample_json, json!([null, "left"]));
    assert_eq!(
        serde_json::from_value::<StereoSample>(sample_json).unwrap(),
        sample
    );

    assert_eq!(SignalPacket::default(), SignalPacket::Idle);
    assert_eq!(
        serde_json::to_value(SignalPacket::Idle).unwrap(),
        json!("Idle")
    );

    let track_sparse = SignalPacket::Track {
        title: "Dawn".to_owned(),
        subtitle: None,
        tempo: None,
    };
    let track_json = serde_json::to_value(&track_sparse).unwrap();
    assert_eq!(track_json, json!({ "Track": { "title": "Dawn" } }));
    assert_eq!(
        serde_json::from_value::<SignalPacket>(track_json).unwrap(),
        track_sparse
    );

    let window = SignalPacket::Window(None, Some("mono".to_owned()));
    let window_json = serde_json::to_value(&window).unwrap();
    assert_eq!(window_json, json!({ "Window": [null, "mono"] }));
    assert_eq!(
        serde_json::from_value::<SignalPacket>(window_json).unwrap(),
        window
    );

    let zod = zod::render(&SignalPacket::schema(), TimestampTarget::default());
    assert!(
        zod.contains("subtitle: z.exactOptional(z.string())"),
        "{zod}"
    );
    assert!(
        zod.contains("z.tuple([z.number().int().nullable(), z.string().nullable()])"),
        "{zod}"
    );
}

#[payload]
#[derive(Debug, Copy, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
struct Envelope<T>
where
    T: Copy,
{
    body: Option<T>,
}

#[test]
fn preserves_generics_and_existing_derives() {
    assert_payload_traits::<Envelope<i32>>();
    let wrapped = Envelope { body: Some(42) };
    let copy = wrapped;
    let value = serde_json::to_value(copy).unwrap();
    assert_eq!(value, json!({"body":42}));
    assert_eq!(
        serde_json::from_value::<Envelope<i32>>(value).unwrap(),
        wrapped
    );
}

#[payload(skip(Eq))]
struct SensorReading {
    celsius: f64,
    note: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Schema)]
struct ManualStamp(String);

#[payload(skip(PartialEq))]
struct DispatchRecord {
    stamp: ManualStamp,
    memo: Option<String>,
}

#[payload(skip(PartialEq))]
#[derive(Default)]
struct CalibrationSample {
    stamp: Option<ManualStamp>,
}

#[test]
fn explicit_and_implicit_trait_skips() {
    let reading = SensorReading {
        celsius: 21.5,
        note: None,
    };
    let value = serde_json::to_value(&reading).unwrap();
    assert_eq!(
        serde_json::from_value::<SensorReading>(value).unwrap(),
        reading
    );
    let record: DispatchRecord = serde_json::from_value(json!({"stamp":"ok"})).unwrap();
    assert_eq!(record.stamp.0, "ok");
    assert_eq!(
        serde_json::to_value(CalibrationSample::default()).unwrap(),
        json!({})
    );
}
