//! What `Entity.startRiding`, `Entity.removeVehicle` and `Entity.canUsePortal` do for riders of every class.
use crate::game::{
    ServerGame,
    commands::data::entity_key,
    native_entity_refs::tests::with_game,
    native_guest_turn_tests::{give_admitted_guest_body, with_guests},
    sculk_server::TEST_POSTED_EVENTS,
    server_side::{ServerTurn, native_entity_riding::tests::lay_floor},
};
use mod_api::StartRidingRefusal;
use sunrise_core::geometry::Vec3;
use sunrise_gameplay_common::game::chat_common::ChatCommonGameExt1 as _;
use sunrise_gameplay_common::game::commands_common::Target;
use sunrise_gameplay_common::game::native_entity_refs_common::NativeEntityRefsCommonGameExt1 as _;
use sunrise_sim::{
    mobs::{MobEvent, Who},
    motion::PlayerMotion,
    store::occupant::ServerOccupant,
};

const AT: [f64; 3] = [0.5, 64.0, 0.5];

fn summon(
    game: &mut ServerGame<'_>,
    lp: &mut ServerTurn,
    kind: &str,
    nbt: &str,
    at: [f64; 3],
) -> Target {
    let nbt = format!("{{NoGravity:1b,NoAI:1b,{nbt}}}");
    game.summon_with_nbt(lp, &format!("minecraft:{kind}"), at, &nbt)
        .unwrap_or_else(|e| panic!("{kind}: {e:?}"))
        .unwrap_or_else(|| panic!("{kind} is live"))
}

/// Runs `test` over a stone floor whose top is y 64.
fn floor(test: impl FnOnce(&mut ServerGame<'_>, &mut ServerTurn)) {
    with_game(|game| {
        game.with_turn(|game, lp| {
            lay_floor(game, lp);
            game.build_registries();
            test(game, lp);
        });
    });
}

fn position(lp: &ServerTurn, t: Target) -> Vec3 {
    let key = entity_key(lp, t.entity_id().unwrap()).expect("a live entity");
    lp.common.lv.store.base(key).unwrap().position()
}

fn rides(lp: &ServerTurn, t: Target) -> bool {
    let key = entity_key(lp, t.entity_id().unwrap()).expect("a live entity");
    let riding = lp.common.lv.store.riding();
    riding.is_passenger(ServerOccupant::Entity(key))
}

fn mount(game: &mut ServerGame<'_>, lp: &mut ServerTurn, rider: Target, vehicle: Target) {
    assert!(
        game.start_riding_target(lp, rider, vehicle, true),
        "{rider:?} mounts {vehicle:?}"
    );
}

fn stop(game: &mut ServerGame<'_>, lp: &mut ServerTurn, rider: Target) {
    let entity = game.entity(lp, rider.entity_id().unwrap()).unwrap();
    assert!(game.entity_stop_riding(lp, entity), "{rider:?} gets off");
}

/// The mount and dismount events posted while `f` runs.
fn ride_events<R>(f: impl FnOnce() -> R) -> (R, Vec<(&'static str, [f64; 3])>) {
    TEST_POSTED_EVENTS.with(|events| *events.borrow_mut() = Some(Vec::new()));
    let out = f();
    let posted = TEST_POSTED_EVENTS.with(|events| events.borrow_mut().take().unwrap());
    let rides = ["minecraft:entity_mount", "minecraft:entity_dismount"];
    let posted = posted
        .into_iter()
        .filter(|e| rides.contains(&e.0))
        .map(|e| (e.0, e.1))
        .collect();
    (out, posted)
}

/// `Entity.canUsePortal(false)` refuses a passenger of any class but `ThrowableProjectile`, whose override always answers true.
#[test]
#[ignore = "daily"]
fn no_passenger_uses_a_portal_but_a_throwable() {
    let stone = "Item:{id:\"minecraft:stone\",count:1}";
    floor(|game, lp| {
        for (kind, nbt, free, riding) in [
            ("item", stone, true, false),
            ("experience_orb", "Value:1s", true, false),
            ("armor_stand", "", true, false),
            ("arrow", "", true, false),
            ("trident", "", true, false),
            ("fireball", "", true, false),
            ("wind_charge", "", true, false),
            ("tnt", "fuse:80s", true, false),
            ("falling_block", "Time:1", true, false),
            ("oak_boat", "", true, false),
            ("minecart", "", true, false),
            ("tnt_minecart", "", true, false),
            ("zombie", "", true, false),
            ("snowball", "", true, true),
            ("egg", "", true, true),
            ("ender_pearl", "", true, true),
            ("experience_bottle", "", true, true),
            ("splash_potion", "", true, true),
            ("ender_dragon", "", false, false),
            ("wither", "", false, false),
        ] {
            let asked = |game: &ServerGame<'_>, lp: &ServerTurn, t: Target| {
                let key = entity_key(lp, t.entity_id().unwrap()).unwrap();
                game.can_use_portal(lp, key, lp.common.lv.store.base(key).unwrap())
            };
            let vehicle = summon(game, lp, "pig", "", AT);
            let rider = summon(game, lp, kind, nbt, AT);
            assert_eq!(asked(game, lp, rider), free, "a {kind} on its own");
            mount(game, lp, rider, vehicle);
            assert_eq!(asked(game, lp, rider), riding, "a {kind} on a pig");
            assert!(asked(game, lp, vehicle), "the pig under a {kind}");
            stop(game, lp, rider);
            assert_eq!(asked(game, lp, rider), free, "a {kind} off the pig");
            assert!(game.as_console(lp, |g, lp| g.run_command(lp, "kill @e[type=!player]")));
            game.tick_entities_walk(lp, true).unwrap();
        }
    });
}

/// `Entity.startRiding` posts `ENTITY_MOUNT` and `Entity.removeVehicle` posts `ENTITY_DISMOUNT`, whatever rides, both at the vehicle.
#[test]
#[ignore = "daily"]
fn every_rider_is_heard_mounting_and_getting_off() {
    floor(|game, lp| {
        let vehicle = summon(game, lp, "minecart", "", AT);
        for (kind, nbt) in [
            ("pig", ""),
            ("armor_stand", ""),
            ("item", "Item:{id:\"minecraft:stone\",count:1}"),
            ("arrow", ""),
            ("oak_boat", ""),
            ("tnt", "fuse:80s"),
            ("ender_dragon", ""),
        ] {
            let rider = summon(game, lp, kind, nbt, [2.5, 64.0, 2.5]);
            let ((), heard) = ride_events(|| mount(game, lp, rider, vehicle));
            assert_eq!(heard, [("minecraft:entity_mount", AT)], "a {kind}");
            let ((), heard) = ride_events(|| stop(game, lp, rider));
            assert_eq!(heard, [("minecraft:entity_dismount", AT)], "a {kind}");
        }
        let stand = summon(game, lp, "armor_stand", "Tags:[killme]", [2.5, 64.0, 2.5]);
        let ((), heard) = ride_events(|| mount(game, lp, stand, vehicle));
        assert_eq!(heard, [("minecraft:entity_mount", AT)]);
        let (killed, heard) =
            ride_events(|| game.as_console(lp, |g, lp| g.run_command(lp, "kill @e[tag=killme]")));
        assert!(killed);
        assert_eq!(heard, [("minecraft:entity_dismount", AT)]);
    });
}

/// `EntityType.loadPassengersRecursive` passes `startRiding` false for `sendEventAndTriggers`; `Entity.setRemoved` stops the riders' ride, which is heard.
#[test]
#[ignore = "daily"]
fn a_loaded_rider_is_silent_and_one_whose_vehicle_dies_is_heard() {
    floor(|game, lp| {
        let riders = "Passengers:[{id:\"minecraft:pig\",NoAI:1b},{id:\"minecraft:armor_stand\"}]";
        let (cart, heard) = ride_events(|| summon(game, lp, "minecart", riders, AT));
        assert_eq!(heard, []);
        let entity = game.entity(lp, cart.entity_id().unwrap()).unwrap();
        let (gone, heard) = ride_events(|| game.entity_discard(lp, entity));
        assert!(gone);
        assert_eq!(heard, [("minecraft:entity_dismount", AT); 2]);
    });
}

/// `Entity.removePassenger` starts the rider's `boardingCooldown` of 60 ticks, which `Entity.canRide` reads unless the ride is forced.
#[test]
#[ignore = "daily"]
fn every_rider_waits_out_its_boarding_cooldown_unless_forced() {
    floor(|game, lp| {
        for (kind, nbt) in [
            ("pig", ""),
            ("armor_stand", ""),
            ("item", "Item:{id:\"minecraft:stone\",count:1}"),
            ("minecart", ""),
        ] {
            let vehicle = summon(game, lp, "minecart", "", AT);
            let rider = summon(game, lp, kind, nbt, [2.5, 64.0, 2.5]);
            let plain = |game: &mut ServerGame<'_>, lp: &mut ServerTurn| {
                game.try_start_riding_target(lp, rider, vehicle, false)
            };
            assert_eq!(plain(game, lp), Ok(()), "a {kind} boards");
            stop(game, lp, rider);
            let refused = Err(StartRidingRefusal::CannotRide);
            assert_eq!(plain(game, lp), refused, "a {kind} just off");
            mount(game, lp, rider, vehicle);
            stop(game, lp, rider);
            for _ in 0..59 {
                game.tick_entities_walk(lp, true).unwrap();
            }
            assert_eq!(plain(game, lp), refused, "a {kind} after 59 ticks");
            game.tick_entities_walk(lp, true).unwrap();
            assert_eq!(plain(game, lp), Ok(()), "a {kind} after 60 ticks");
            assert!(game.as_console(lp, |g, lp| g.run_command(lp, "kill @e[type=!player]")));
            game.tick_entities_walk(lp, true).unwrap();
        }
    });
}

/// `WitherBoss.canRide`, `Warden.canRide` and `EnderDragon.canRide` return false.
#[test]
#[ignore = "daily"]
fn a_boss_and_a_warden_ride_only_when_forced() {
    floor(|game, lp| {
        for kind in ["wither", "warden", "ender_dragon"] {
            let vehicle = summon(game, lp, "minecart", "", AT);
            let rider = summon(game, lp, kind, "", [2.5, 64.0, 2.5]);
            let refused = Err(StartRidingRefusal::CannotRide);
            let plain = game.try_start_riding_target(lp, rider, vehicle, false);
            assert_eq!(plain, refused, "a {kind}");
            mount(game, lp, rider, vehicle);
        }
    });
}

/// `LivingEntity.stopRiding` sets the dragon down where its vehicle lets it off.
#[test]
#[ignore = "daily"]
fn a_dragon_gets_off_where_its_vehicle_lets_it() {
    floor(|game, lp| {
        let pig = summon(game, lp, "pig", "", [0.5, 70.0, 0.5]);
        let dragon = summon(game, lp, "ender_dragon", "", [2.5, 70.0, 2.5]);
        mount(game, lp, dragon, pig);
        stop(game, lp, dragon);
        // No floor is in reach of the pig's search, so on top of its box.
        let top = 70.0 + f64::from(0.9_f32);
        assert_eq!(position(lp, dragon), Vec3::new(0.5, top, 0.5));
    });
}

/// `LivingEntity.baseTick` under water, `LivingEntity.stabAttack` and `Entity.ejectPassengers` all call `stopRiding`, which places the rider.
#[test]
#[ignore = "daily"]
fn water_a_stab_and_an_eject_set_the_rider_down_off_the_mount() {
    floor(|game, lp| {
        let top = Vec3::new(0.5, 64.0 + f64::from(0.9_f32), 0.5);
        for how in ["water", "stab", "eject"] {
            let pig = summon(game, lp, "pig", "", AT);
            let zombie = summon(game, lp, "zombie", "IsBaby:0b", [2.5, 64.0, 2.5]);
            let (mob, id) = (pig.entity_id().unwrap(), zombie.entity_id().unwrap());
            mount(game, lp, zombie, pig);
            match how {
                "water" => {
                    let key = entity_key(lp, id).unwrap();
                    let m = lp.common.lv.bodies.mobs.get_mut(key).unwrap();
                    m.fluids.eye_in_water = true;
                    game.dismount_underwater_mob_riders(lp);
                }
                "stab" => {
                    let target = Who::Mob(id);
                    game.mount_event(lp, &MobEvent::StabDismount { target });
                }
                _ => {
                    let from = Vec3::new(0.5, 64.0, 0.5);
                    game.mount_event(lp, &MobEvent::EjectPassengers { mob, from });
                }
            }
            assert!(!rides(lp, zombie), "{how}");
            assert_eq!(position(lp, zombie), top, "{how}");
            assert!(game.as_console(lp, |g, lp| g.run_command(lp, "kill @e[type=!player]")));
            game.tick_entities_walk(lp, true).unwrap();
        }
    });
}

/// `Entity.startRiding` fires `START_RIDING_TRIGGER` for each player of `getIndirectPassengersStream`, whoever mounts.
#[test]
#[ignore = "daily"]
fn every_player_aboard_hears_a_goat_mount_the_boat() {
    const GOAT: &str = "minecraft:husbandry/ride_a_boat_with_a_goat";
    with_guests(|game| {
        game.with_turn(|game, lp| {
            lay_floor(game, lp);
            game.build_registries();
            let boat = summon(game, lp, "oak_boat", "", AT);
            for conn in [12, 13] {
                let body = PlayerMotion::new(game.motion, Vec3::new(2.5, 64.0, 2.5));
                let hub = &mut game.server.lan.as_mut().unwrap().hub;
                hub.update_guest(conn, |g| g.dimension = lp.common.lv.dim().id().into())
                    .unwrap();
                give_admitted_guest_body(game, lp, conn, body, true);
                mount(game, lp, Target::Guest(conn), boat);
            }
            let aboard = |game: &ServerGame<'_>| {
                [12, 13].map(|conn| {
                    let host = game.server.lan.as_ref().unwrap();
                    let key = host.hub.guest(conn).unwrap().player;
                    let progress = &game.server.players.get(key).unwrap().common.adv_progress;
                    progress.has(GOAT, "ride_a_boat_with_a_goat")
                })
            };
            assert_eq!(aboard(game), [false; 2], "no goat yet");
            let tree = game.advancement_tree();
            assert!(tree.list.iter().any(|a| a.id == GOAT), "{GOAT} is loaded");
            let goat = summon(game, lp, "goat", "", [2.5, 64.0, 2.5]);
            mount(game, lp, goat, boat);
            assert_eq!(aboard(game), [true; 2]);
        });
    });
}
