"""Hand-written items for the language control. Each entry is used at most once."""

# present past
VERBS = """
walk walked; jump jumped; help helped; paint painted; cook cooked; open opened;
close closed; call called; clean cleaned; dance danced; laugh laughed; smile smiled;
talk talked; listen listened; watch watched; wait waited; work worked; start started;
stop stopped; finish finished; push pushed; pull pulled; kick kicked; climb climbed;
cross crossed; follow followed; visit visited; travel traveled; arrive arrived; ask asked;
answer answered; explain explained; repeat repeated; remember remembered; decide decided;
agree agreed; argue argued; apologize apologized; thank thanked; invite invited;
welcome welcomed; hug hugged; kiss kissed; love loved; hate hated; enjoy enjoyed;
worry worried; cry cried; try tried; study studied; carry carried; marry married;
hurry hurried; copy copied; reply replied; apply applied; plan planned; shop shopped;
drop dropped; stir stirred; chop chopped; bake baked; boil boiled; fry fried; taste tasted;
order ordered; pay paid; count counted; add added; measure measured; check checked;
fix fixed; repair repaired; build built; use used; move moved; lift lifted; touch touched;
point pointed; wave waved; clap clapped; knock knocked; lock locked; turn turned;
park parked; land landed; sail sailed; row rowed; fish fished; camp camped; hike hiked;
rest rested; relax relaxed; snore snored; yawn yawned; cough coughed; sneeze sneezed;
breathe breathed; whisper whispered; shout shouted; scream screamed; pray prayed;
vote voted; protest protested; print printed; type typed; email emailed; post posted;
search searched; download downloaded; save saved; delete deleted; record recorded;
report reported; publish published; edit edited; review reviewed; improve improved;
practice practiced; train trained; compete competed; score scored; fail failed;
pass passed; join joined; quit quit; retire retired; hire hired; wash washed; dry dried;
iron ironed; fold folded; pack packed; collect collected; share shared; borrow borrowed;
return returned; exchange exchanged; plant planted; water watered; harvest harvested;
eat ate; drink drank; sleep slept; wake woke; run ran; swim swam; fly flew; drive drove;
ride rode; write wrote; read read; speak spoke; say said; tell told; think thought;
know knew; understand understood; forget forgot; begin began; win won; lose lost; find found;
keep kept; hold held; bring brought; buy bought; sell sold; give gave; take took; get got;
make made; do did; have had; see saw; hear heard; feel felt; meet met; leave left;
come came; sit sat; stand stood; fall fell; rise rose; throw threw; catch caught; hit hit;
cut cut; break broke; choose chose; draw drew; sing sang; teach taught; fight fought;
hide hid; steal stole; wear wore; tear tore; send sent; spend spent; lend lent; bend bent;
dig dug; feed fed; lead led; shoot shot; grow grew; blow blew; freeze froze; shake shook;
sweep swept; swear swore; forgive forgave; hang hung; ring rang; sink sank; bite bit
"""

# country = capital, leaving out countries whose capital has two common names
CAPITALS = """
France = Paris; Germany = Berlin; Italy = Rome; Portugal = Lisbon; Greece = Athens;
Poland = Warsaw; Austria = Vienna; Hungary = Budapest; Norway = Oslo; Denmark = Copenhagen;
Finland = Helsinki; Ireland = Dublin; Belgium = Brussels; Russia = Moscow; Turkey = Ankara;
Iran = Tehran; Iraq = Baghdad; Syria = Damascus; Lebanon = Beirut; Jordan = Amman;
Saudi Arabia = Riyadh; Qatar = Doha; Oman = Muscat; Egypt = Cairo; Libya = Tripoli;
Tunisia = Tunis; Algeria = Algiers; Morocco = Rabat; Sudan = Khartoum;
Ethiopia = Addis Ababa; Kenya = Nairobi; Somalia = Mogadishu; Nigeria = Abuja;
Ghana = Accra; Senegal = Dakar; Angola = Luanda; Zambia = Lusaka; Zimbabwe = Harare;
Japan = Tokyo; China = Beijing; South Korea = Seoul; North Korea = Pyongyang;
Vietnam = Hanoi; Thailand = Bangkok; Laos = Vientiane; Cambodia = Phnom Penh;
Malaysia = Kuala Lumpur; Indonesia = Jakarta; the Philippines = Manila; Nepal = Kathmandu;
Bangladesh = Dhaka; Pakistan = Islamabad; Afghanistan = Kabul; Australia = Canberra;
New Zealand = Wellington; Fiji = Suva; Canada = Ottawa; Mexico = Mexico City; Cuba = Havana;
Jamaica = Kingston; Haiti = Port-au-Prince; Honduras = Tegucigalpa; Nicaragua = Managua;
Panama = Panama City; Venezuela = Caracas; Ecuador = Quito; Peru = Lima; Chile = Santiago;
Argentina = Buenos Aires; Uruguay = Montevideo; the Czech Republic = Prague;
Slovakia = Bratislava; Slovenia = Ljubljana; Croatia = Zagreb; Serbia = Belgrade;
Bulgaria = Sofia; Romania = Bucharest; Albania = Tirana; North Macedonia = Skopje;
Estonia = Tallinn; Latvia = Riga; Lithuania = Vilnius; Belarus = Minsk; Georgia = Tbilisi;
Armenia = Yerevan; Azerbaijan = Baku; Uzbekistan = Tashkent; Iceland = Reykjavik;
Switzerland = Bern; the Netherlands = Amsterdam; the United Kingdom = London;
Cyprus = Nicosia; Malta = Valletta; Uganda = Kampala; Rwanda = Kigali; Mozambique = Maputo;
Madagascar = Antananarivo; Namibia = Windhoek; Botswana = Gaborone; Mali = Bamako;
Niger = Niamey; Bhutan = Thimphu; Kyrgyzstan = Bishkek; Bahrain = Manama
"""

# kind: things of that kind, with their article
KINDS = """
bird: An eagle, An owl, A robin, A parrot, A penguin, A pigeon, A crow, A swan, A hawk, A falcon,
 A pelican, A flamingo, A seagull, A woodpecker, A canary;
fish: A salmon, A trout, A tuna, A cod, A shark, A herring, A sardine, A goldfish, A catfish, A carp;
fruit: An apple, A banana, An orange, A pear, A peach, A plum, A mango, A cherry, A strawberry,
 A grape, A pineapple, A lemon, A kiwi, A papaya, A blueberry;
vegetable: A potato, An onion, A cabbage, A cauliflower, A radish, A turnip, A leek, A zucchini;
insect: An ant, A bee, A wasp, A butterfly, A beetle, A mosquito, A grasshopper, A moth, A cricket,
 A dragonfly;
tree: An oak, A pine, A maple, A birch, A willow, A cedar, An elm, A redwood, A spruce, A beech;
flower: A rose, A tulip, A daisy, A lily, An orchid, A sunflower, A daffodil, A carnation;
dog: A poodle, A beagle, A bulldog, A dachshund, A Labrador, A greyhound, A Rottweiler, A terrier;
car: A sedan, A convertible, A hatchback, A limousine;
hat: A fedora, A beret, A sombrero, A beanie
"""


def _entries(text):
    return [" ".join(entry.split()) for entry in text.split(";")]


def questions():
    """Yield (type, unique key, worked examples, question, answer)."""
    examples = "Today I play. Yesterday I played.\nToday I go. Yesterday I went.\n"
    for entry in _entries(VERBS):
        present, past = entry.split()
        yield "past tense", present, examples, f"Today I {present}. Yesterday I", f" {past}"
    examples = "The capital of Spain is Madrid.\nThe capital of India is New Delhi.\n"
    for entry in _entries(CAPITALS):
        country, capital = entry.split(" = ")
        yield "capital", country, examples, f"The capital of {country} is", f" {capital}"
    examples = "A sparrow is a kind of bird.\nA carrot is a kind of vegetable.\n"
    for entry in _entries(KINDS):
        kind, things = entry.split(": ")
        for thing in things.split(", "):
            yield "kind", thing, examples, f"{thing} is a kind of", f" {kind}"
